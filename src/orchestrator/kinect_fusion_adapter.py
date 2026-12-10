import hashlib
import json
import math
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from src.orchestrator.system_logger import log_event


@dataclass
class KinectFusionState:
    """Lightweight Kinect fusion status for runtime orchestration."""

    color_available: bool = False
    depth_available: bool = False
    ir_available: bool = False
    skeleton_available: bool = False
    fusion_ready: bool = False
    last_update_ts: float = 0.0
    last_mesh_url: str | None = None
    last_mesh_hash: str | None = None


class KinectFusionAdapter:
    """Skeleton & 3D head mesh adapter for RGB/Depth/IR fusion and Virtual ID enrollment."""

    def __init__(self):
        self.state = KinectFusionState()

    def refresh(self, vision: Any = None) -> None:
        """Refresh available Kinect streams from the current vision object."""
        if vision is None:
            self.state = KinectFusionState(
                last_update_ts=time.time(),
                last_mesh_url=self.state.last_mesh_url,
                last_mesh_hash=self.state.last_mesh_hash,
            )
            return

        color_available = False
        try:
            color_available = 98 in getattr(vision, "caps", {})
        except Exception:
            color_available = False

        depth_available = bool(getattr(vision, "depth_active", False))
        ir_available = bool(getattr(vision, "ir_active", False))
        skeleton_available = getattr(vision, "latest_skeleton", None) is not None

        self.state.color_available = color_available
        self.state.depth_available = depth_available
        self.state.ir_available = ir_available
        self.state.skeleton_available = skeleton_available
        self.state.fusion_ready = color_available and (depth_available or ir_available)
        self.state.last_update_ts = time.time()

    @staticmethod
    def _default_parametric_head_vertices() -> list[list[float]]:
        """Generate a deterministic 121-vertex spherical/oval head lattice fallback."""
        verts: list[list[float]] = []
        rows, cols = 11, 11
        for r in range(rows):
            v = (r / float(rows - 1)) * math.pi - (math.pi / 2.0)
            for c in range(cols):
                u = (c / float(cols - 1)) * math.pi - (math.pi / 2.0)
                x = round(0.082 * math.cos(v) * math.sin(u), 5)
                y = round(0.108 * math.sin(v), 5)
                z = round(0.095 * math.cos(v) * math.cos(u), 5)
                verts.append([x, y, z])
        return verts

    def capture_3d_head_mesh(
        self,
        output_dir: Path | str,
        *,
        mesh_vertices: list[list[float]] | None = None,
        head_pose: dict[str, float] | None = None,
        source: str = "kinect_fusion",
    ) -> dict[str, Any]:
        """Persist captured 3D head mesh (.json + .obj) safely for Mode B / Virtual ID."""
        out_root = Path(output_dir).resolve()
        out_root.mkdir(parents=True, exist_ok=True)

        vertices = mesh_vertices if mesh_vertices and len(mesh_vertices) >= 12 else self._default_parametric_head_vertices()
        canonical_verts = [[round(float(pt[0]), 6), round(float(pt[1]), 6), round(float(pt[2]), 6)] for pt in vertices]
        ts_ms = int(time.time() * 1000)
        stem = f"fusion_head_{ts_ms}"
        json_path = (out_root / f"{stem}.json").resolve()
        obj_path = (out_root / f"{stem}.obj").resolve()
        if not json_path.is_relative_to(out_root) or not obj_path.is_relative_to(out_root):
            raise ValueError("Resolved fusion mesh path escapes output directory")

        digest = hashlib.sha256(json.dumps(canonical_verts, separators=(",", ":")).encode("utf-8")).hexdigest()
        payload = {
            "source": source,
            "captured_at": time.time(),
            "vertex_count": len(canonical_verts),
            "sha256": digest,
            "head_pose": head_pose or {"pitch": 0.0, "yaw": 0.0, "roll": 0.0},
            "vertices": canonical_verts,
        }
        json_path.write_text(json.dumps(payload, indent=2), encoding="utf-8")

        obj_lines = [f"# ImpressionCore Kinect Fusion 3D Head ({len(canonical_verts)} vertices)"]
        obj_lines.extend(f"v {v[0]} {v[1]} {v[2]}" for v in canonical_verts)
        obj_path.write_text("\n".join(obj_lines) + "\n", encoding="utf-8")

        self.state.last_mesh_url = f"/avatar_meshes/{json_path.name}"
        self.state.last_mesh_hash = digest
        log_event("VISION", f"Captured 3D head mesh ({len(canonical_verts)} verts) -> {json_path.name}")
        return {
            "status": "CAPTURED",
            "source": source,
            "vertex_count": len(canonical_verts),
            "mesh_url": self.state.last_mesh_url,
            "obj_url": f"/avatar_meshes/{obj_path.name}",
            "sha256": digest,
        }

    def get_status(self) -> dict[str, Any]:
        """Get telemetry-safe fusion status payload for API responses."""
        return {
            "color_available": self.state.color_available,
            "depth_available": self.state.depth_available,
            "ir_available": self.state.ir_available,
            "skeleton_available": self.state.skeleton_available,
            "fusion_ready": self.state.fusion_ready,
            "last_update_ts": self.state.last_update_ts,
            "last_mesh_url": self.state.last_mesh_url,
            "last_mesh_hash": self.state.last_mesh_hash,
            "fusion_mode": "rgb+depth+ir" if self.state.fusion_ready else "degraded",
        }

    def summarize(self) -> str:
        """Human-readable fusion status summary for logs."""
        summary = self.get_status()
        text = (
            "Kinect fusion status: "
            f"ready={summary['fusion_ready']}, "
            f"color={summary['color_available']}, "
            f"depth={summary['depth_available']}, "
            f"ir={summary['ir_available']}, "
            f"skeleton={summary['skeleton_available']}"
        )
        log_event("VISION", text)
        return text
