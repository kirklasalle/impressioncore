#!/usr/bin/env python3
"""
Manifold-Constrained Hyper-Connections (MHC) Layer
DeepSeek Breakthrough Architecture (arXiv:2512.24880)

MISSION: Restore identity mapping using the Doubly Stochastic Manifold.
Created: 2026-01-05
"""

import logging
import math

import torch
import torch.nn as nn
import torch.nn.functional as F

logger = logging.getLogger(__name__)


class SinkhornKnopp(nn.Module):
    """Projects square matrices onto the Doubly Stochastic Manifold (Birkhoff polytope)."""

    def __init__(self, iterations: int = 20, epsilon: float = 1e-8, use_exp: bool = False):
        super().__init__()
        self.iterations = iterations
        self.epsilon = epsilon
        self.use_exp = use_exp

    def forward(self, matrix: torch.Tensor) -> torch.Tensor:
        """Apply Sinkhorn-Knopp iterative normalization in float32 for numerical stability."""
        orig_dtype = matrix.dtype
        work = matrix.float()
        if self.use_exp:
            # Exponential barrier matching DeepSeek mHC (arXiv:2512.24880) with max subtraction
            m_proj = torch.exp(work - work.amax(dim=(-2, -1), keepdim=True)) + self.epsilon
        else:
            m_proj = work.abs() + self.epsilon

        for _ in range(self.iterations):
            m_proj = m_proj / (m_proj.sum(dim=-1, keepdim=True) + self.epsilon)
            m_proj = m_proj / (m_proj.sum(dim=-2, keepdim=True) + self.epsilon)

        return m_proj.to(orig_dtype)


class ManifoldHyperConnection(nn.Module):
    """DeepSeek-style multi-stream (4x4 default) Manifold-Constrained Hyper-Connection."""

    def __init__(
        self,
        embed_dim: int,
        num_streams: int = 4,
        sinkhorn_iters: int = 20,
        dynamic: bool = True,
        alpha_init: float = 0.01,
    ) -> None:
        super().__init__()
        if num_streams < 1:
            raise ValueError("num_streams must be >= 1")
        self.embed_dim = embed_dim
        self.num_streams = num_streams
        self.dynamic = dynamic
        self.projector = SinkhornKnopp(iterations=sinkhorn_iters, use_exp=True)

        # Static logits initialized near identity residual mapping on stream 0
        h_pre_init = torch.full((num_streams,), -2.0)
        h_pre_init[0] = 2.0
        self.h_pre_logits = nn.Parameter(h_pre_init)
        self.h_post_logits = nn.Parameter(torch.zeros(num_streams))

        eye = torch.eye(num_streams)
        self.h_res_logits = nn.Parameter(4.0 * eye - 4.0 * (1.0 - eye))

        if self.dynamic:
            flat_dim = num_streams * embed_dim
            self.phi_pre = nn.Linear(flat_dim, num_streams, bias=False)
            self.phi_post = nn.Linear(flat_dim, num_streams, bias=False)
            self.phi_res = nn.Linear(flat_dim, num_streams * num_streams, bias=False)
            nn.init.normal_(self.phi_pre.weight, std=1.0 / math.sqrt(max(1, flat_dim)))
            nn.init.normal_(self.phi_post.weight, std=1.0 / math.sqrt(max(1, flat_dim)))
            nn.init.normal_(self.phi_res.weight, std=1.0 / math.sqrt(max(1, flat_dim)))
            self.alpha_pre = nn.Parameter(torch.tensor(alpha_init))
            self.alpha_post = nn.Parameter(torch.tensor(alpha_init))
            self.alpha_res = nn.Parameter(torch.tensor(alpha_init))

    @staticmethod
    def expand_streams(x: torch.Tensor, num_streams: int = 4) -> torch.Tensor:
        """Expand `[B, S, D]` hidden states into `[B, S, n, D]` residual streams."""
        return x.unsqueeze(-2).expand(*x.shape[:-1], num_streams, x.shape[-1]).contiguous()

    @staticmethod
    def collapse_streams(x_streams: torch.Tensor) -> torch.Tensor:
        """Collapse `[B, S, n, D]` residual streams back to `[B, S, D]`."""
        return x_streams.mean(dim=-2)

    def compute_mixing_matrices(
        self, x_streams: torch.Tensor
    ) -> tuple[torch.Tensor, torch.Tensor, torch.Tensor]:
        """Compute constrained `H_pre`, `H_post`, and doubly-stochastic `H_res`."""
        batch, seq_len, n, dim = x_streams.shape
        pre_logits = self.h_pre_logits.view(1, 1, n).expand(batch, seq_len, n)
        post_logits = self.h_post_logits.view(1, 1, n).expand(batch, seq_len, n)
        res_logits = self.h_res_logits.view(1, 1, n, n).expand(batch, seq_len, n, n)

        if self.dynamic:
            flat = x_streams.reshape(batch, seq_len, n * dim)
            rms = torch.sqrt(torch.mean(flat.float() * flat.float(), dim=-1, keepdim=True) + 1e-6).to(flat.dtype)
            normed = flat / rms
            pre_logits = pre_logits + self.alpha_pre * self.phi_pre(normed)
            post_logits = post_logits + self.alpha_post * self.phi_post(normed)
            res_logits = res_logits + self.alpha_res * self.phi_res(normed).view(batch, seq_len, n, n)

        h_pre = torch.sigmoid(pre_logits)
        h_post = 2.0 * torch.sigmoid(post_logits)
        h_res = self.projector(res_logits)
        return h_pre, h_post, h_res

    def prepare_sublayer_input(
        self, x_streams: torch.Tensor
    ) -> tuple[torch.Tensor, tuple[torch.Tensor, torch.Tensor, torch.Tensor]]:
        """Read aggregated single-stream `[B, S, D]` input for Attention or MoE sublayer."""
        h_pre, h_post, h_res = self.compute_mixing_matrices(x_streams)
        sublayer_in = torch.einsum("bsn,bsnd->bsd", h_pre, x_streams)
        return sublayer_in, (h_pre, h_post, h_res)

    @staticmethod
    def merge_sublayer_output(
        x_streams: torch.Tensor,
        sublayer_out: torch.Tensor,
        matrices: tuple[torch.Tensor, torch.Tensor, torch.Tensor],
    ) -> torch.Tensor:
        """Mix parallel streams via doubly-stochastic `H_res` and write sublayer output."""
        _, h_post, h_res = matrices
        residual_mix = torch.einsum("bsij,bsjd->bsid", h_res, x_streams)
        write_back = h_post.unsqueeze(-1) * sublayer_out.unsqueeze(-2)
        return residual_mix + write_back

    def forward(self, x_streams: torch.Tensor, sublayer_fn) -> torch.Tensor:
        sublayer_in, matrices = self.prepare_sublayer_input(x_streams)
        sublayer_out = sublayer_fn(sublayer_in)
        return self.merge_sublayer_output(x_streams, sublayer_out, matrices)

class MHCProjection(nn.Linear):
    """
    Manifold-Constrained Linear Layer.
    Wraps standard nn.Linear and projects square weights onto the doubly stochastic manifold.
    Rectangular weight matrices (in_features != out_features) cannot satisfy row-sum == col-sum == 1
    and automatically bypass Sinkhorn-Knopp projection.
    """
    def __init__(
        self,
        in_features: int,
        out_features: int,
        bias: bool = True,
        iterations: int = 20,
        use_exp: bool = True,
    ):
        super().__init__(in_features, out_features, bias)
        # NOV-01 v1.3.0: Smooth exponential Sinkhorn barrier avoids non-differentiable abs() cusp at 0
        self.projector = SinkhornKnopp(iterations=iterations, use_exp=use_exp)
        self.mhc_enabled = True
        if in_features != out_features:
            logger.debug(
                "MHCProjection(%d, %d) is non-square; Sinkhorn-Knopp projection bypassed.",
                in_features,
                out_features,
            )

    def forward(self, input: torch.Tensor) -> torch.Tensor:
        if self.mhc_enabled and self.in_features == self.out_features:
            # Apply doubly stochastic projection only to square residual-mixing matrices
            constrained_weight = self.projector(self.weight)
            return F.linear(input, constrained_weight, self.bias)
        return super().forward(input)

def apply_mhc_to_layer(layer: nn.Module, iterations: int = 20):
    """
    Utility to wrap an existing linear layer with MHC constraints.
    """
    if not isinstance(layer, nn.Linear):
        return layer

    mhc_layer = MHCProjection(
        layer.in_features,
        layer.out_features,
        bias=layer.bias is not None,
        iterations=iterations
    )
    with torch.no_grad():
        mhc_layer.weight.copy_(layer.weight)
        if layer.bias is not None:
            mhc_layer.bias.copy_(layer.bias)

    return mhc_layer
