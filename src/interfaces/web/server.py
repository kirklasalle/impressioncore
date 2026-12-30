#!/usr/bin/env python3
r"""
ImpressionCore: Server

Decomposed Flask application entry point for ImpressionCore. Wires up modular
blueprints and starts the server. Optimized for memory-constrained environments
(e.g., GTX 1050 Ti 4GB VRAM).
"""

import hmac
import os
import sys
import warnings
import json
import threading
import time
from pathlib import Path

# Suppress pynvml deprecation FutureWarning (internal to PyTorch, cosmetic only)
warnings.filterwarnings("ignore", message=".*pynvml.*deprecated.*", category=FutureWarning)

# Ensure project root and 'src' are in sys.path for direct execution
project_root = os.path.abspath(os.path.join(os.path.dirname(__file__), '../../../'))
if project_root not in sys.path:
    sys.path.insert(0, project_root)
src_path = os.path.join(project_root, 'src')
if src_path not in sys.path:
    sys.path.insert(0, src_path)

from flask import Flask, jsonify, render_template, request, send_from_directory, g, session
from flask_cors import CORS

from src.core.config.cors_config import get_allowed_origins
from src.core.utils.rich_logging import get_rich_logger
from src.core.utils.tokenizer_utils import generate_text, load_generative_model_and_tokenizer

# Optional multimodal pipeline integration
try:
    from src.core.ai.inference.pipelines.multimodal_pipeline import create_pipeline
    PIPELINE_AVAILABLE = True
except ImportError as e:
    print(f"Warning: Multimodal pipeline not available: {e}")
    PIPELINE_AVAILABLE = False
    create_pipeline = None

# Import route blueprints individually so an optional/untracked module
# (e.g. gitignored src/deployment) never disables the core Builder blueprints.
web_blueprint = None
_OPTIONAL_BLUEPRINTS = []
_BLUEPRINT_SPECS = [
    ("web", "interfaces.web.routes", "web"),
    ("config_bp", "interfaces.web.routes.configuration", "config_bp"),
    ("tokenizer_training_bp", "interfaces.web.routes.tokenizer_training", "tokenizer_training_bp"),
    ("model_viz_bp", "interfaces.web.routes.model_visualization", "model_viz"),
    ("training_viz_bp", "interfaces.web.routes.training_visualization", "training_viz"),
    ("deployment_bp", "interfaces.web.routes.deployment", "deployment_bp"),
    ("training_bp", "interfaces.web.routes.training_routes", "training_bp"),
    ("model_definition_bp", "interfaces.web.routes.model_definition", "model_definition"),
    ("metrics_bp", "interfaces.web.routes.metrics", "metrics_bp"),
    ("builder_bp", "interfaces.web.routes.builder", "builder_bp"),
    ("builder_views_bp", "interfaces.web.routes.builder_views", "builder_views_bp"),
    ("workbench_bp", "interfaces.web.routes.workbench", "workbench_bp"),
]
import importlib as _importlib
for _alias, _mod_name, _attr in _BLUEPRINT_SPECS:
    try:
        _mod = _importlib.import_module(_mod_name)
        _bp = getattr(_mod, _attr)
        if _alias == "web":
            web_blueprint = _bp
        else:
            _OPTIONAL_BLUEPRINTS.append((_alias, _bp))
    except ImportError as e:
        print(f"Warning: Blueprint '{_alias}' unavailable ({_mod_name}): {e}")
WEB_BLUEPRINT_AVAILABLE = bool(web_blueprint or _OPTIONAL_BLUEPRINTS)

def create_app() -> Flask:
    log_dir = Path(project_root) / 'logs'
    log_dir.mkdir(parents=True, exist_ok=True)
    logger = get_rich_logger(__name__, log_file=log_dir / 'web_server.log')
    
    # Enforce data drive availability on startup
    from src.core.config.data_paths import enforce_data_drive
    enforce_data_drive()
    app = Flask(__name__)
    import secrets
    raw_secret = (os.environ.get('FLASK_SECRET_KEY') or '').strip()
    if not raw_secret or raw_secret.lower() in {'impressioncore-secret', 'changeme', 'secret', 'dev'}:
        if raw_secret:
            logger.warning("Ignoring weak/placeholder FLASK_SECRET_KEY; generating ephemeral 256-bit key.")
        raw_secret = secrets.token_hex(32)
    app.secret_key = raw_secret
    
    # Enable CORS for API endpoints using centralized origin allowlist
    CORS(
        app,
        resources={
            r"/api/*": {"origins": get_allowed_origins()},
            r"/training/api/*": {"origins": get_allowed_origins()},
            r"/tokenizer/*": {"origins": get_allowed_origins()},
        },
        supports_credentials=True,
    )

    _PROTECTED_PREFIXES = ("/api/", "/training/api/", "/tokenizer/")
    _PUBLIC_POST_PATHS = frozenset({"/login", "/logout"})

    def _requires_builder_auth(path: str, method: str) -> bool:
        if method == "OPTIONS":
            return False
        if path.startswith(_PROTECTED_PREFIXES):
            return True
        if method not in {"GET", "HEAD"} and path not in _PUBLIC_POST_PATHS:
            return True
        return False

    # Request Trace and API key enforcement hooks
    @app.before_request
    def before_request():
        g.start_time = time.time()
        logger.info(f"Trace Request: {request.remote_addr} - {request.method} {request.path}")
        api_key = os.environ.get("IMPRESSIONCORE_API_KEY", "").strip()
        if _requires_builder_auth(request.path, request.method):
            supplied = request.headers.get("X-API-Key", "")
            has_key = bool(api_key) and bool(supplied) and hmac.compare_digest(supplied.encode(), api_key.encode())
            if not has_key and "user" not in session:
                return jsonify({"success": False, "error": "Invalid or missing Builder API credentials"}), 401

    # Prevent stale HTML on hard refresh and log trace response
    @app.after_request
    def after_request_handler(response):
        if response.content_type and 'text/html' in response.content_type:
            response.headers['Cache-Control'] = 'no-cache, no-store, must-revalidate'
            response.headers['Pragma'] = 'no-cache'
            response.headers['Expires'] = '0'
        
        duration = ""
        if hasattr(g, 'start_time'):
            duration = f" in {((time.time() - g.start_time) * 1000):.2f}ms"
        
        logger.info(f"Trace Response: {request.method} {request.path} -> Status {response.status_code}{duration}")
        return response

    builder_client_dist = os.path.join(project_root, 'src', 'interfaces', 'builder_client', 'dist')
    builder_client_assets = os.path.join(builder_client_dist, 'assets')
    has_builder_react = os.path.exists(os.path.join(builder_client_dist, 'index.html'))
    if has_builder_react:
        logger.info(f"✅ React Builder client detected at: {builder_client_dist}")
    else:
        logger.info("ℹ️ React Builder client not found (falling back to Jinja templates)")

    # Optional multimodal pipeline
    pipeline = None
    if PIPELINE_AVAILABLE:
        try:
            logger.info("Initializing multimodal pipeline...")
            pipeline = create_pipeline(device='auto')
            logger.info("✅ Multimodal pipeline initialized")
        except Exception as e:
            logger.error(f"Failed to initialize pipeline: {e}")
            pipeline = None

    # Inject variables/states into builder blueprint module
    if WEB_BLUEPRINT_AVAILABLE:
        try:
            import interfaces.web.routes.builder as builder_module
            builder_module.pipeline = pipeline
            builder_module.project_root = project_root
            builder_module.builder_client_dist = builder_client_dist
            builder_module.has_builder_react = has_builder_react
            builder_module.builder_client_assets = builder_client_assets
        except ImportError as e:
            logger.warning(f"Builder module state injection skipped: {e}")

    # Register available route blueprints
    if WEB_BLUEPRINT_AVAILABLE:
        if web_blueprint is not None:
            app.register_blueprint(web_blueprint)
        for _alias, _bp in _OPTIONAL_BLUEPRINTS:
            app.register_blueprint(_bp)

        # Alias blueprint endpoints to unprefixed names for legacy templates.
        for rule in app.url_map.iter_rules():
            if '.' in rule.endpoint:
                alias = rule.endpoint.split('.', 1)[1]
                if alias not in app.view_functions:
                    app.add_url_rule(
                        rule.rule,
                        endpoint=alias,
                        view_func=app.view_functions[rule.endpoint],
                        methods=rule.methods,
                        defaults=rule.defaults,
                    )
        route_count = len(list(app.url_map.iter_rules()))
        logger.info(f"All route blueprints registered successfully ({route_count} routes)")

    return app

# --- Entry point to run the Flask server ---
if __name__ == "__main__":
    # Filter out noisy favicon.ico requests from the access log
    import logging as _logging
    class _FaviconFilter(_logging.Filter):
        def filter(self, record):
            return '/favicon.ico' not in record.getMessage()
    _logging.getLogger('werkzeug').addFilter(_FaviconFilter())

    app = create_app()
    # Bind loopback-only by default and disable Werkzeug debugger unless explicitly enabled.
    host = os.environ.get("IMPRESSIONCORE_BUILDER_HOST", "127.0.0.1")
    port = int(os.environ.get("IMPRESSIONCORE_BUILDER_PORT", "5000"))
    debug = os.environ.get("IMPRESSIONCORE_DEBUG", "0") == "1"
    # use_reloader=False prevents double startup (pipeline loads once)
    app.run(host=host, port=port, debug=debug, use_reloader=False)
