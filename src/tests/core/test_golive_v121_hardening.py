"""Regression suite for ImpressionCore v1.2.1 Go-Live security, correctness, and hardware hardening."""

from __future__ import annotations

import asyncio
import contextlib
import importlib.util
import io
import pickle
from pathlib import Path
from unittest.mock import patch

import numpy as np
import pytest
import torch

from agent0core.core.guardian_agent import GuardianAgent
from agent0core.core.llama_cpp_supervisor import LlamaCppSupervisor
from agent0core.core.tools.training_tool import TrainingTool
from src.core.config.presets import OFFERING_PRESETS, resolve_hardware_precision_and_attention
from src.core.models.impressioncore_b3_architecture import (
    B3Config,
    B3Config3B,
    EfficientMultiHeadLatentAttention,
    ImpressionCoreB3Model,
)
from src.core.quantization.turboquant import TurboQuantCompressor
from src.core.quantization.turboquant_config import TurboQuantConfig
from src.core.utils.safe_load import safe_torch_load
from src.inference.turboquant_kv_cache import TurboQuantKVCache
from src.tools.calculator_tool import CalculatorTool

REPO_ROOT = Path(__file__).resolve().parents[3]


class _LosslessKVCache:
    """Minimal lossless appending KV cache used to prove exact train-vs-cached-eval equivalence."""

    def __init__(self) -> None:
        self._store: dict[int, tuple[torch.Tensor, torch.Tensor]] = {}

    def append(self, layer_idx: int, k: torch.Tensor, v: torch.Tensor) -> None:
        if layer_idx not in self._store:
            self._store[layer_idx] = (k.clone(), v.clone())
        else:
            ok, ov = self._store[layer_idx]
            self._store[layer_idx] = (torch.cat([ok, k], dim=-2), torch.cat([ov, v], dim=-2))

    def retrieve(self, layer_idx: int) -> tuple[torch.Tensor, torch.Tensor]:
        return self._store[layer_idx]

    def clear(self) -> None:
        self._store.clear()


def test_sec01_sec03_arch01_flask_builder_auth_secret_and_blueprint_isolation(tmp_path, monkeypatch):
    """SEC-01/SEC-03/ARCH-01: Default-deny auth, weak secret rejection, and isolated blueprint imports."""
    monkeypatch.setenv("IMPRESSIONCORE_API_KEY", "test-go-live-key-v121")
    monkeypatch.setenv("FLASK_SECRET_KEY", "impressioncore-secret")

    from src.interfaces.web.server import create_app

    app = create_app()
    app.config["UPLOAD_FOLDER"] = str(tmp_path / "uploads")
    assert app.secret_key != "impressioncore-secret"
    assert len(str(app.secret_key)) >= 32

    client = app.test_client()
    # Core Builder routes remain mounted even if optional deployment module is missing
    auth_headers = {"X-API-Key": "test-go-live-key-v121"}
    presets_resp = client.get("/api/v1/builder/model/presets", headers=auth_headers)
    assert presets_resp.status_code == 200

    # Unauthenticated calls to mutating / protected Builder blueprints are denied
    assert client.post("/training/api/checkpoints/delete", json={"path": "evil.pt"}).status_code == 401
    assert client.post("/tokenizer/delete/not-a-uuid").status_code == 401
    assert client.post("/data_prep/upload").status_code == 401

    # Authenticated traversal and malformed-UUID attempts are blocked
    bad_uuid = client.post("/tokenizer/delete/not-a-uuid", headers=auth_headers)
    assert bad_uuid.status_code == 400
    bad_tok = client.post("/tokenizer/delete/..%2F..%2Fsecret", headers=auth_headers)
    assert bad_tok.status_code in (400, 404, 405)

    bad_ckpt = client.post(
        "/training/api/checkpoints/delete",
        json={"path": str(REPO_ROOT / "pyproject.toml")},
        headers=auth_headers,
    )
    assert bad_ckpt.status_code in (400, 403, 404)

    traversal_upload = client.post(
        "/data_prep/upload",
        data={"file": (io.BytesIO(b"hello"), "../../escape.txt")},
        content_type="multipart/form-data",
        headers=auth_headers,
    )
    # secure_filename neutralizes traversal into confined upload root (HTML view redirects 302)
    assert traversal_upload.status_code in (200, 302, 400)
    assert not (REPO_ROOT / "escape.txt").exists()
    assert not (tmp_path / "escape.txt").exists()


def test_sec02_safe_torch_load_and_training_tool_fail_closed(tmp_path):
    """SEC-02: safe_torch_load never falls back to weights_only=False; TrainingTool confines paths."""

    class _UntrustedObject:
        def __reduce__(self):
            return (eval, ("1 + 1",))

    malicious_pt = tmp_path / "malicious.pt"
    malicious_pt.write_bytes(pickle.dumps(_UntrustedObject()))

    with pytest.raises((pickle.UnpicklingError, RuntimeError)):
        safe_torch_load(malicious_pt, map_location="cpu")

    tool = TrainingTool()
    outside = tmp_path / "outside.pt"
    torch.save({"w": torch.zeros(2)}, outside)
    res = asyncio.run(tool._checkpoint_info(str(outside)))
    res_text = str(res).lower()
    assert (
        "denied" in res_text
        or "outside" in res_text
        or "invalid" in res_text
        or "not found" in res_text
        or "error" in res_text
    )


def test_sec04_identity_blocks_raw_vector_bypass_and_mfa_downgrade(tmp_path, monkeypatch):
    """SEC-04: /v1/identity/verify rejects raw-vector challenge bypass and client MFA downgrade."""
    from fastapi import FastAPI
    from fastapi.testclient import TestClient

    from src.core.security.identity.virtual_id_vault import OfficialVirtualIDVault
    from src.interfaces import api_state
    from src.interfaces.routes import identity as identity_routes

    vault = OfficialVirtualIDVault(tmp_path / "vault.db", passphrase="unit-test-passphrase")
    monkeypatch.setattr(api_state, "virtual_id_vault", vault)

    app = FastAPI()
    app.include_router(identity_routes.router)
    client = TestClient(app)

    face_vec = np.ones(512, dtype=np.float32)
    face_vec /= np.linalg.norm(face_vec)
    voice_vec = np.ones(192, dtype=np.float32)
    voice_vec /= np.linalg.norm(voice_vec)

    enrolled = vault.enroll_identity(
        "Test Subject",
        face_embedding=face_vec.tolist(),
        voiceprint=voice_vec.tolist(),
    )
    did = enrolled["did"]

    # Attempt 1: Active challenge with raw embedding ONLY (no visual face/depth media) must fail closed
    ch = client.post("/v1/identity/challenge", json={"subject_hint": "Test Subject"}).json()
    bypass = client.post(
        "/v1/identity/verify",
        json={
            "did": did,
            "challenge_id": ch["challenge_id"],
            "observed_poses": ch["pose_sequence"],
            "spoken_transcript": ch["spoken_phrase"],
            "face_embedding": face_vec.tolist(),
            "voiceprint": voice_vec.tolist(),
        },
    )
    assert bypass.status_code == 403 or bypass.json().get("verified") is False

    # Attempt 2: Client tries allow_single_factor_fallback=True when both face & voice are enrolled
    downgrade = client.post(
        "/v1/identity/verify",
        json={
            "did": did,
            "face_embedding": face_vec.tolist(),
            "allow_single_factor_fallback": True,
        },
    )
    assert downgrade.status_code == 403 or downgrade.json().get("verified") is False


def test_sec05_sec06_sec08_no_wildcard_cors_or_disabled_tls():
    """SEC-05/SEC-06/SEC-08: Zero wildcard CORS in active services and zero CERT_NONE in MCP IPA."""
    for rel in (
        "src/services/api/app.py",
        "src/services/api/app_v2.py",
        "src/services/production_inference_server.py",
        "src/services/text_generation/api.py",
    ):
        text = (REPO_ROOT / rel).read_text(encoding="utf-8")
        assert 'allow_origins=["*"]' not in text, f"Wildcard CORS found in {rel}"

    sse_text = (REPO_ROOT / "src/services/sse/run_server.py").read_text(encoding="utf-8")
    assert "debug=True" not in sse_text
    assert "host='0.0.0.0'" not in sse_text and 'host="0.0.0.0"' not in sse_text

    for rel in (".mcp/ipa/server.py", ".mcp/ipa/server_ultimate.py"):
        text = (REPO_ROOT / rel).read_text(encoding="utf-8")
        assert "ssl.CERT_NONE" not in text, f"Disabled TLS verification in {rel}"
        assert "check_hostname = False" not in text, f"Disabled TLS hostname check in {rel}"


def test_sec07_mcp_web_search_ssrf_guard():
    """SEC-07: .mcp/web-search URL validator rejects loopback, link-local metadata, and file://."""
    spec = importlib.util.spec_from_file_location("mcp_web_search_server_test", REPO_ROOT / ".mcp/web-search/server.py")
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    # Load only the module source functions safely without executing __main__
    with patch.dict("sys.modules", {"mcp": None}), contextlib.suppress(SystemExit):
        spec.loader.exec_module(mod)
    validator = getattr(mod, "_validate_public_http_url", None)
    assert callable(validator)
    for bad_url in (
        "http://127.0.0.1:5000/api/v1/builder/model/presets",
        "http://169.254.169.254/latest/meta-data/",
        "http://localhost:8000/health",
        "file:///C:/Windows/win.ini",
    ):
        with pytest.raises(ValueError):
            validator(bad_url)


def test_sec09_calculator_tool_ast_sandbox():
    """SEC-09: CalculatorTool handles math safely and rejects PEP 3131 / RCE / exponent DoS."""
    calc = CalculatorTool()
    assert calc.calculate("2 + 3 * 4") == "14"
    assert calc.calculate("sqrt(81)") == "9"
    assert calc.calculate("__import__('os').system('echo pwn')").startswith("Error:")
    assert calc.calculate("\uff3f\uff3fimport\uff3f\uff3f('os')").startswith("Error:")
    assert calc.calculate("9**9**9").startswith("Error:")


def test_corr05_b3_unified_attention_incremental_kv_and_3b_param_scale():
    """CORR-05: Unified train/eval attention weights, O(T) KV cache decode, normalized linear attn, ~3B B3Config3B."""
    torch.manual_seed(123)
    attn = EfficientMultiHeadLatentAttention(embed_dim=32, num_heads=4, dropout=0.0)
    attn.eval()
    x = torch.randn(2, 6, 32)
    out_uncached, _ = attn(x, layer_idx=0)

    attn.kv_cache = _LosslessKVCache()
    out_cached, _ = attn(x, layer_idx=0)
    torch.testing.assert_close(out_uncached, out_cached, atol=1e-5, rtol=1e-5)

    # Incremental generate keeps KV cache length strictly O(T) (prompt + new - 1)
    cfg = B3Config(
        embed_dim=32,
        num_heads=4,
        num_layers=2,
        vocab_size=64,
        num_experts=4,
        expert_dim=32,
        experts_per_token=2,
        max_seq_length=32,
        use_gradient_checkpointing=False,
    )
    model = ImpressionCoreB3Model(cfg)
    model.eval()
    kv_cache = TurboQuantKVCache(TurboQuantConfig(bits_per_channel=3.5, block_size=16), num_layers=2)
    for layer in model.layers:
        layer.attention.kv_cache = kv_cache

    prompt = torch.randint(0, 64, (1, 4))
    out_ids = model.generate(prompt, max_new_tokens=5, temperature=0.0, eos_token_id=None)
    assert out_ids.shape == (1, 9)
    k_cached, _ = kv_cache.retrieve(0)
    # 4 prompt + 4 subsequent single-token appends (5th generated token doesn't re-enter forward) = 8
    assert k_cached.size(2) == 8

    # Normalized linear attention remains bounded on long sequences (not proportional to seq_len)
    long_x = torch.ones(1, 256, 32)
    lin_out = attn.apply_linear_attention(long_x)
    assert torch.isfinite(lin_out).all()
    assert lin_out.abs().max().item() < 50.0

    # Authentic ~3B B3Config3B parameter budget verified on meta device
    with torch.device("meta"):
        m3b = ImpressionCoreB3Model(B3Config3B())
        total_params = sum(p.numel() for p in m3b.parameters())
    assert 2_800_000_000 <= total_params <= 3_500_000_000, f"Unexpected B3Config3B params: {total_params:,}"


def test_corr06_perf02_turboquant_zero_residual_exactness_and_cache():
    """CORR-06/PERF-02: Zero vectors stay exact under QJL, FP32 byte math is exact, matrices hit cache."""
    comp = TurboQuantCompressor(TurboQuantConfig(bits_per_channel=3.5, block_size=32, use_qjl_residual=True))

    zeros = torch.zeros(2, 64, dtype=torch.float32)
    cz = comp.compress(zeros)
    assert cz.numel_original() == 2 * 64 * 4  # FP32 = 4 bytes/elem
    rec_z = comp.decompress(cz)
    torch.testing.assert_close(rec_z, zeros, atol=1e-6, rtol=0.0)

    # Repeated compress/decompress calls reuse cached sign/projection matrices
    x1 = torch.randn(2, 64, dtype=torch.float16)
    x2 = torch.randn(2, 64, dtype=torch.float16)
    c1 = comp.compress(x1)
    assert c1.numel_original() == 2 * 64 * 2  # FP16 = 2 bytes/elem
    _ = comp.decompress(c1)
    cache_size_after_first = len(comp.qjl._proj_cache)
    c2 = comp.compress(x2)
    _ = comp.decompress(c2)
    assert len(comp.qjl._proj_cache) == cache_size_after_first == 1


def test_hw02_pascal_precision_and_flash_attn_gating():
    """HW-02: Pascal sm_61 disables FlashAttention-2 and FP16/BF16; Ada/L4 sm_89 keeps them enabled."""
    b3_model = OFFERING_PRESETS["b3_504m"]["model"]
    pascal = resolve_hardware_precision_and_attention(b3_model, compute_capability=(6, 1))
    assert pascal["flashAttention"] is False
    assert pascal["precision"] == "fp32"

    l4 = resolve_hardware_precision_and_attention(b3_model, compute_capability=(8, 9))
    assert l4["flashAttention"] is True
    assert l4["precision"] == "bf16"

    agent = GuardianAgent(LlamaCppSupervisor())
    assert agent.config["flashAttn"] is False
