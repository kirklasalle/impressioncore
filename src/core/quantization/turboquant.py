"""TurboQuant: Online vector quantization with near-optimal distortion rate.

Pure PyTorch implementation of the TurboQuant algorithm (arXiv:2504.19874,
ICLR 2026) for KV cache compression and vector search quantization.

Two-stage algorithm:
  1. PolarQuant: Random rotation → concentrated Beta distribution on
     coordinates → optimal per-coordinate scalar quantization.
  2. QJL residual: 1-bit Quantized Johnson-Lindenstrauss transform on the
     residual error for unbiased inner product estimation.

All operations are GPU-compatible pure PyTorch — no custom CUDA kernels.

Reference: https://arxiv.org/abs/2504.19874
"""

import logging
import math
from dataclasses import dataclass

import torch
import torch.nn as nn

from src.core.quantization.turboquant_config import TurboQuantConfig

logger = logging.getLogger(__name__)


def pack_bits(values: torch.Tensor, bits: int) -> torch.Tensor:
    """Physically bit-pack unsigned integer values (`1..8` bits per item) into `uint8`."""
    if bits < 1 or bits > 8:
        raise ValueError(f"bits must be in [1, 8], got {bits}")
    if bits == 8:
        return (values.to(torch.int64) & 0xFF).to(torch.uint8).reshape(-1).contiguous()

    flat = (values.reshape(-1).to(torch.int64)) & ((1 << bits) - 1)
    numel = flat.numel()
    if numel == 0:
        return torch.empty((0,), dtype=torch.uint8, device=values.device)

    pad = (-numel) % 8
    if pad:
        flat = torch.nn.functional.pad(flat, (0, pad))
    groups = flat.view(-1, 8)
    bit_shifts = (torch.arange(8, device=values.device, dtype=torch.int64) * bits).unsqueeze(0)
    packed_i64 = torch.sum(groups << bit_shifts, dim=-1)  # max 7*8 = 56 bits -> fits signed int64
    byte_shifts = (torch.arange(bits, device=values.device, dtype=torch.int64) * 8).unsqueeze(0)
    packed_bytes = ((packed_i64.unsqueeze(-1) >> byte_shifts) & 0xFF).to(torch.uint8)
    return packed_bytes.reshape(-1).contiguous()


def unpack_bits(
    packed: torch.Tensor,
    bits: int,
    original_shape: tuple[int, ...],
    *,
    dtype: torch.dtype = torch.int8,
) -> torch.Tensor:
    """Unpack bit-packed `uint8` tensor back to exact `original_shape` integer values."""
    if bits < 1 or bits > 8:
        raise ValueError(f"bits must be in [1, 8], got {bits}")
    numel = 1
    for dim_sz in original_shape:
        numel *= dim_sz
    if bits == 8:
        return packed[:numel].to(dtype).view(original_shape)
    if numel == 0:
        return torch.empty(original_shape, dtype=dtype, device=packed.device)

    groups_bytes = packed.reshape(-1, bits).to(torch.int64)
    byte_shifts = (torch.arange(bits, device=packed.device, dtype=torch.int64) * 8).unsqueeze(0)
    packed_i64 = torch.sum(groups_bytes << byte_shifts, dim=-1)
    bit_shifts = (torch.arange(8, device=packed.device, dtype=torch.int64) * bits).unsqueeze(0)
    unpacked = (packed_i64.unsqueeze(-1) >> bit_shifts) & ((1 << bits) - 1)
    return unpacked.reshape(-1)[:numel].to(dtype).view(original_shape)


@dataclass
class CompressedTensor:
    """Container for a TurboQuant-compressed tensor.

    Supports both true sub-byte physical bit-packing (`bit_packed=True`)
    for real RAM/VRAM footprint reduction and unpacked legacy inputs.
    """

    codes: torch.Tensor  # uint8 bit-packed bytes (when bit_packed=True) or int8 codes
    scales: torch.Tensor  # per-block scale factors
    offsets: torch.Tensor  # per-block offset (zero-point)
    rotation_seed: int  # seed used to generate the rotation matrix
    qjl_signs: torch.Tensor | None  # 1-bit QJL sign tensor (bit-packed uint8 if bit_packed), or None
    original_shape: tuple[int, ...]
    original_dtype: torch.dtype
    bits: int
    bit_packed: bool = False
    qjl_norms: torch.Tensor | None = None  # per-vector residual L2 norms (float16) for unbiased QJL

    def actual_bytes(self) -> int:
        """Actual allocated tensor storage in bytes across codes, scales, offsets, and QJL."""
        code_bytes = self.codes.numel() * self.codes.element_size()
        param_bytes = (
            self.scales.numel() * self.scales.element_size() + self.offsets.numel() * self.offsets.element_size()
        )
        qjl_bytes = self.qjl_signs.numel() * self.qjl_signs.element_size() if self.qjl_signs is not None else 0
        norm_bytes = self.qjl_norms.numel() * self.qjl_norms.element_size() if self.qjl_norms is not None else 0
        return code_bytes + param_bytes + qjl_bytes + norm_bytes

    def numel_compressed(self) -> int:
        """Compressed storage in bytes (exact allocated bytes when `bit_packed=True`)."""
        if self.bit_packed:
            return self.actual_bytes()
        code_bytes = math.ceil(self.codes.numel() * self.bits / 8)
        param_bytes = (self.scales.numel() + self.offsets.numel()) * self.scales.element_size()
        qjl_bytes = math.ceil(self.qjl_signs.numel() / 8) if self.qjl_signs is not None else 0
        norm_bytes = self.qjl_norms.numel() * self.qjl_norms.element_size() if self.qjl_norms is not None else 0
        return code_bytes + param_bytes + qjl_bytes + norm_bytes

    def numel_original(self) -> int:
        """Original tensor storage in bytes computed from actual `original_dtype` element width."""
        total_elements = 1
        for s in self.original_shape:
            total_elements *= s
        elem_bytes = torch.empty((), dtype=self.original_dtype).element_size()
        return total_elements * elem_bytes

    @property
    def compression_ratio(self) -> float:
        orig = self.numel_original()
        return orig / max(self.numel_compressed(), 1)


class RandomRotation(nn.Module):
    """Applies a deterministic pseudo-random orthogonal rotation.

    Uses a randomized Hadamard-like transform via random sign flips followed
    by a normalized random projection. For dimensions that are powers of 2,
    uses the fast Walsh-Hadamard pattern; otherwise falls back to a random
    orthogonal matrix generated from a seeded QR decomposition.

    The rotation induces a concentrated Beta distribution on the coordinates
    of unit-norm vectors, which is the key insight enabling PolarQuant's
    efficient per-coordinate scalar quantization.
    """

    _MAX_CACHE_ENTRIES = 64

    def __init__(self, dim: int, rotation_type: str = "hadamard"):
        super().__init__()
        self.dim = dim
        self.rotation_type = rotation_type
        self._signs_cache: dict[tuple[int, int, str], torch.Tensor] = {}
        self._ortho_cache: dict[tuple[int, int, str, torch.dtype], torch.Tensor] = {}

    def _generate_signs(self, seed: int, dim: int, device: torch.device) -> torch.Tensor:
        """Generate and cache deterministic random ±1 sign vector from seed."""
        key = (int(seed), int(dim), str(device))
        cached = self._signs_cache.get(key)
        if cached is not None:
            return cached
        gen = torch.Generator(device="cpu")
        gen.manual_seed(seed)
        signs = (torch.randint(0, 2, (dim,), generator=gen, dtype=torch.float32) * 2 - 1).to(device)
        if len(self._signs_cache) >= self._MAX_CACHE_ENTRIES:
            self._signs_cache.clear()
        self._signs_cache[key] = signs
        return signs

    def _hadamard_transform(self, x: torch.Tensor) -> torch.Tensor:
        """Fast Walsh-Hadamard transform in O(n log n).

        Works on the last dimension. Pads to nearest power of 2 if needed.
        """
        *batch_shape, dim = x.shape
        # Pad to power of 2
        log2_dim = math.ceil(math.log2(max(dim, 1)))
        padded_dim = 2**log2_dim
        if padded_dim != dim:
            x = torch.nn.functional.pad(x, (0, padded_dim - dim))

        # Butterfly operations
        h = 1
        while h < padded_dim:
            x_reshaped = x.view(*batch_shape, padded_dim // (2 * h), 2, h)
            a = x_reshaped[..., 0, :].clone()
            b = x_reshaped[..., 1, :].clone()
            x_reshaped[..., 0, :] = a + b
            x_reshaped[..., 1, :] = a - b
            x = x_reshaped.view(*batch_shape, padded_dim)
            h *= 2

        # Normalize and trim back
        x = x / math.sqrt(padded_dim)
        if padded_dim != dim:
            x = x[..., :dim]
        return x

    def _random_orthogonal(self, seed: int, dim: int, device: torch.device, dtype: torch.dtype) -> torch.Tensor:
        """Generate and cache a random orthogonal matrix via QR decomposition."""
        key = (int(seed), int(dim), str(device), dtype)
        cached = self._ortho_cache.get(key)
        if cached is not None:
            return cached
        gen = torch.Generator(device="cpu")
        gen.manual_seed(seed)
        random_matrix = torch.randn(dim, dim, generator=gen, dtype=torch.float32)
        q, r = torch.linalg.qr(random_matrix)
        # Ensure proper rotation (det = +1) by flipping sign of columns where diagonal of R is negative
        d = torch.diag(r)
        q = (q * torch.sign(d).unsqueeze(0)).to(device=device, dtype=dtype)
        if len(self._ortho_cache) >= self._MAX_CACHE_ENTRIES:
            self._ortho_cache.clear()
        self._ortho_cache[key] = q
        return q

    def rotate(self, x: torch.Tensor, seed: int) -> torch.Tensor:
        """Apply random rotation to the last dimension of x."""
        original_dtype = x.dtype
        x = x.float()
        dim = x.shape[-1]
        is_pow2 = dim > 0 and (dim & (dim - 1)) == 0

        if self.rotation_type == "hadamard" and is_pow2:
            # Random sign flip + Hadamard = exact orthogonal rotation for power-of-2 dims
            signs = self._generate_signs(seed, dim, x.device)
            x = x * signs
            x = self._hadamard_transform(x)
        else:
            # Full random orthogonal matrix (exact inverse for non-power-of-2 dims)
            rot = self._random_orthogonal(seed, dim, x.device, x.dtype)
            x = x @ rot

        return x.to(original_dtype)

    def inverse_rotate(self, x: torch.Tensor, seed: int) -> torch.Tensor:
        """Apply inverse rotation (transpose of the rotation matrix)."""
        original_dtype = x.dtype
        x = x.float()
        dim = x.shape[-1]
        is_pow2 = dim > 0 and (dim & (dim - 1)) == 0

        if self.rotation_type == "hadamard" and is_pow2:
            # Hadamard is self-inverse; signs are self-inverse
            x = self._hadamard_transform(x)
            signs = self._generate_signs(seed, dim, x.device)
            x = x * signs
        else:
            rot = self._random_orthogonal(seed, dim, x.device, x.dtype)
            x = x @ rot.T

        return x.to(original_dtype)


class PolarQuantScalarQuantizer(nn.Module):
    """Per-coordinate scalar quantizer for rotated vectors.

    After random rotation, vector coordinates follow a concentrated Beta
    distribution. This quantizer exploits that concentration by applying a
    uniform scalar quantizer per coordinate with block-wise scale/offset
    parameters, achieving near-optimal MSE distortion.
    """

    def __init__(self, bits: int = 3, block_size: int = 64):
        super().__init__()
        self.bits = bits
        self.block_size = block_size
        self.num_levels = 2**bits
        self.q_min = 0
        self.q_max = self.num_levels - 1

    def quantize(self, x: torch.Tensor) -> tuple[torch.Tensor, torch.Tensor, torch.Tensor]:
        """Quantize tensor to integer codes with per-block scale and offset.

        Args:
            x: Input tensor of any shape. Last dim is quantized in blocks.

        Returns:
            codes: int8 quantized codes, same shape as x.
            scales: per-block scale factors.
            offsets: per-block offsets (zero points).
        """
        original_shape = x.shape
        x_flat = x.float()

        # Process in blocks along the last dimension
        last_dim = x_flat.shape[-1]
        if last_dim % self.block_size == 0:
            num_blocks = last_dim // self.block_size
        else:
            # Pad to block boundary
            pad_size = self.block_size - (last_dim % self.block_size)
            x_flat = torch.nn.functional.pad(x_flat, (0, pad_size))
            num_blocks = x_flat.shape[-1] // self.block_size

        # Reshape: (..., num_blocks, block_size)
        batch_shape = x_flat.shape[:-1]
        x_blocked = x_flat.view(*batch_shape, num_blocks, self.block_size)

        # Compute per-block min/max
        block_min = x_blocked.amin(dim=-1, keepdim=True)
        block_max = x_blocked.amax(dim=-1, keepdim=True)

        # Scale and offset
        scale_range = block_max - block_min
        scales = scale_range / self.q_max
        scales = scales.clamp(min=1e-8)
        offsets = block_min

        # Quantize
        codes = torch.round((x_blocked - offsets) / scales).clamp(self.q_min, self.q_max)
        codes = codes.to(torch.int8)

        # Reshape codes back, trim padding
        codes = codes.view(*batch_shape, -1)
        if codes.shape[-1] != original_shape[-1]:
            codes = codes[..., : original_shape[-1]]

        # Squeeze the keepdim
        scales = scales.squeeze(-1)
        offsets = offsets.squeeze(-1)

        return codes, scales, offsets

    def dequantize(
        self, codes: torch.Tensor, scales: torch.Tensor, offsets: torch.Tensor, original_last_dim: int
    ) -> torch.Tensor:
        """Dequantize codes back to float tensor.

        Args:
            codes: int8 quantized codes.
            scales: per-block scale factors.
            offsets: per-block offsets.
            original_last_dim: original last dimension size (for unpadding).

        Returns:
            Dequantized float tensor with original shape.
        """
        batch_shape = codes.shape[:-1]
        last_dim = codes.shape[-1]

        # Pad codes if needed to match block structure
        if last_dim % self.block_size != 0:
            pad_size = self.block_size - (last_dim % self.block_size)
            codes = torch.nn.functional.pad(codes, (0, pad_size))

        num_blocks = codes.shape[-1] // self.block_size
        codes_blocked = codes.view(*batch_shape, num_blocks, self.block_size).float()

        # Un-squeeze scales/offsets for broadcasting
        scales_expanded = scales.unsqueeze(-1)
        offsets_expanded = offsets.unsqueeze(-1)

        # Dequantize
        x = codes_blocked * scales_expanded + offsets_expanded

        # Flatten and trim
        x = x.view(*batch_shape, -1)
        if x.shape[-1] != original_last_dim:
            x = x[..., :original_last_dim]

        return x


class QJLResidualCorrector(nn.Module):
    """1-bit Quantized Johnson-Lindenstrauss residual correction.

    Applies a random projection to the quantization residual and stores only
    the sign bits. This eliminates inner-product bias introduced by scalar
    quantization, ensuring unbiased attention score estimation.

    The correction adds ~1 effective bit per channel but provides critical
    accuracy preservation for attention computations.
    """

    _MAX_CACHE_ENTRIES = 64

    def __init__(self, dim: int):
        super().__init__()
        self.dim = dim
        self._proj_cache: dict[tuple[int, int, str], torch.Tensor] = {}

    def _generate_projection(self, seed: int, dim: int, device: torch.device) -> torch.Tensor:
        """Generate and cache a random ±1/sqrt(dim) Rademacher projection matrix."""
        key = (int(seed), int(dim), str(device))
        cached = self._proj_cache.get(key)
        if cached is not None:
            return cached
        gen = torch.Generator(device="cpu")
        gen.manual_seed(seed + 999_999)  # Offset from rotation seed
        # Rademacher random matrix: ±1 entries, scaled by 1/sqrt(dim)
        signs = torch.randint(0, 2, (dim, dim), generator=gen, dtype=torch.float32) * 2 - 1
        proj = (signs / math.sqrt(dim)).to(device)
        if len(self._proj_cache) >= self._MAX_CACHE_ENTRIES:
            self._proj_cache.clear()
        self._proj_cache[key] = proj
        return proj

    def encode(self, residual: torch.Tensor, seed: int) -> torch.Tensor:
        """Project residual and store sign bits as uint8."""
        dim = residual.shape[-1]
        proj = self._generate_projection(seed, dim, residual.device)
        projected = residual.float() @ proj
        sign_bits = (projected > 0).to(torch.uint8)
        return sign_bits

    def decode(
        self,
        sign_bits: torch.Tensor,
        seed: int,
        scale: float | torch.Tensor = 1.0,
    ) -> torch.Tensor:
        """Reconstruct approximate residual from sign bits using scalar or per-vector L2 norm scale."""
        dim = sign_bits.shape[-1]
        proj = self._generate_projection(seed, dim, sign_bits.device)
        signs_float = sign_bits.float() * 2 - 1
        reconstructed = signs_float @ proj.T
        if isinstance(scale, torch.Tensor):
            return reconstructed * scale.to(device=reconstructed.device, dtype=reconstructed.dtype).unsqueeze(-1)
        return reconstructed * scale


class TurboQuantCompressor(nn.Module):
    """TurboQuant two-stage vector quantization compressor.

    Composes PolarQuant scalar quantization with QJL residual correction
    for near-optimal KV cache compression. Training-free — works as a
    drop-in compression layer at inference time.

    Usage:
        config = TurboQuantConfig(bits_per_channel=3.5)
        compressor = TurboQuantCompressor(config)
        compressed = compressor.compress(key_tensor)
        decompressed = compressor.decompress(compressed)
    """

    def __init__(self, config: TurboQuantConfig | None = None, base_seed: int = 31337):
        super().__init__()
        self.config = config or TurboQuantConfig()
        self.rotation = RandomRotation(dim=0, rotation_type=self.config.rotation_type)
        self.quantizer = PolarQuantScalarQuantizer(
            bits=self.config.integer_bits,
            block_size=self.config.block_size,
        )
        self.qjl = QJLResidualCorrector(dim=0)
        self._base_seed = int(base_seed)

    def _next_seed(self) -> int:
        """Return stable per-compressor seed so orthogonal & QJL matrices hit cache."""
        return self._base_seed

    def compress(self, x: torch.Tensor) -> CompressedTensor:
        """Compress a tensor using TurboQuant two-stage algorithm.

        Args:
            x: Input tensor (typically KV cache: [batch, heads, seq, dim] or
               [batch, seq, dim]). Compression operates on the last dimension.

        Returns:
            CompressedTensor with all data needed for decompression.
        """
        if not self.config.enabled:
            # Passthrough: preserve original tensor values without integer truncation
            return CompressedTensor(
                codes=x.clone(),
                scales=torch.tensor([1.0], device=x.device),
                offsets=torch.tensor([0.0], device=x.device),
                rotation_seed=0,
                qjl_signs=None,
                original_shape=x.shape,
                original_dtype=x.dtype,
                bits=16,
            )

        seed = self._next_seed()
        original_shape = x.shape
        original_dtype = x.dtype

        # Stage 1: Random rotation → concentrated coordinate distribution
        self.rotation.dim = x.shape[-1]
        x_rotated = self.rotation.rotate(x, seed)

        # Stage 2: Per-coordinate scalar quantization (PolarQuant)
        codes, scales, offsets = self.quantizer.quantize(x_rotated)

        # Stage 3 (optional): QJL residual correction for unbiased inner product
        qjl_signs = None
        qjl_norms = None
        if self.config.use_qjl_residual:
            # Compute quantization residual and per-vector L2 norms
            x_reconstructed = self.quantizer.dequantize(codes, scales, offsets, x_rotated.shape[-1])
            residual = x_rotated.float() - x_reconstructed
            qjl_norms = torch.linalg.vector_norm(residual, dim=-1).to(torch.float16)

            # Encode residual sign bits (1-bit packed below)
            self.qjl.dim = x.shape[-1]
            qjl_signs = self.qjl.encode(residual, seed)

        packed_codes = pack_bits(codes, self.config.integer_bits)
        packed_qjl = pack_bits(qjl_signs, 1) if qjl_signs is not None else None

        return CompressedTensor(
            codes=packed_codes,
            scales=scales.to(torch.float16),
            offsets=offsets.to(torch.float16),
            rotation_seed=seed,
            qjl_signs=packed_qjl,
            original_shape=original_shape,
            original_dtype=original_dtype,
            bits=self.config.integer_bits,
            bit_packed=True,
            qjl_norms=qjl_norms,
        )

    def decompress(self, compressed: CompressedTensor) -> torch.Tensor:
        """Decompress a TurboQuant-compressed tensor.

        Args:
            compressed: CompressedTensor from compress().

        Returns:
            Decompressed tensor with original shape and dtype.
        """
        if compressed.bits == 16:
            # Passthrough case: was not actually compressed
            return compressed.codes.to(compressed.original_dtype)

        original_last_dim = compressed.original_shape[-1]
        codes = compressed.codes
        qjl_signs = compressed.qjl_signs
        if compressed.bit_packed:
            codes = unpack_bits(codes, compressed.bits, compressed.original_shape, dtype=torch.int8)
            if qjl_signs is not None:
                qjl_signs = unpack_bits(qjl_signs, 1, compressed.original_shape, dtype=torch.uint8)

        scales = compressed.scales.float()
        offsets = compressed.offsets.float()

        # Stage 1: Dequantize from scalar codes
        x_rotated = self.quantizer.dequantize(codes, scales, offsets, original_last_dim)

        # Stage 2: Add unbiased QJL residual correction if available
        if qjl_signs is not None:
            self.qjl.dim = original_last_dim
            if compressed.qjl_norms is not None:
                norms = compressed.qjl_norms.float()
                # Exact QJL estimator: sqrt(pi/2) * (||r||_2 / sqrt(d)), strictly zero on exact/zero blocks
                per_vec_scale = torch.where(
                    norms > 1e-7,
                    norms * math.sqrt(math.pi / (2.0 * max(original_last_dim, 1))),
                    torch.zeros_like(norms),
                )
                residual_approx = self.qjl.decode(qjl_signs, compressed.rotation_seed, scale=per_vec_scale)
            else:
                avg_scale = scales.mean().item()
                residual_approx = self.qjl.decode(qjl_signs, compressed.rotation_seed, scale=avg_scale * 0.5)
            x_rotated = x_rotated + residual_approx

        # Stage 3: Inverse rotation to recover original coordinate space
        self.rotation.dim = original_last_dim
        x = self.rotation.inverse_rotate(x_rotated, compressed.rotation_seed)

        # Restore original shape and dtype
        x = x.view(compressed.original_shape)
        return x.to(compressed.original_dtype)

    def compression_stats(self, compressed: CompressedTensor) -> dict:
        """Return compression statistics for monitoring.

        Args:
            compressed: A CompressedTensor from compress().

        Returns:
            Dict with compression ratio, byte counts, and config info.
        """
        return {
            "compression_ratio": compressed.compression_ratio,
            "original_bytes": compressed.numel_original(),
            "compressed_bytes": compressed.numel_compressed(),
            "actual_bytes": compressed.actual_bytes(),
            "bit_packed": compressed.bit_packed,
            "bits_per_channel": self.config.bits_per_channel,
            "qjl_enabled": compressed.qjl_signs is not None,
            "rotation_type": self.config.rotation_type,
        }
