"""Stateful streaming text utilities for low-latency full-duplex speech."""

from __future__ import annotations

import re

_OPEN_TAG = "<think>"
_CLOSE_TAG = "</think>"
_TERMINAL_CLAUSE_RE = re.compile(r"([.!?\n:;]+)(?=\s|$)")


def _longest_suffix_prefix(text: str, marker: str) -> int:
    """Return length of longest suffix of `text` that matches a prefix of `marker`."""
    max_len = min(len(text), len(marker) - 1)
    for length in range(max_len, 0, -1):
        if text.endswith(marker[:length]):
            return length
    return 0


class ThinkingTagFilter:
    """Strips `<think>...</think>` reasoning spans across arbitrary streaming chunks."""

    def __init__(self, strip_thinking: bool = True) -> None:
        self.strip_thinking = strip_thinking
        self._in_think = False
        self._carry = ""

    def reset(self) -> None:
        self._in_think = False
        self._carry = ""

    def feed(self, chunk: str) -> str:
        """Consume a token delta and return only speakable non-thinking text."""
        if not chunk:
            return ""
        if not self.strip_thinking:
            return chunk

        buf = self._carry + chunk
        self._carry = ""
        out: list[str] = []

        while buf:
            if self._in_think:
                close_idx = buf.find(_CLOSE_TAG)
                if close_idx != -1:
                    buf = buf[close_idx + len(_CLOSE_TAG) :]
                    self._in_think = False
                    # Trim a single leading newline immediately after </think>
                    if buf.startswith("\n"):
                        buf = buf[1:]
                else:
                    keep = _longest_suffix_prefix(buf, _CLOSE_TAG)
                    self._carry = buf[-keep:] if keep else ""
                    buf = ""
            else:
                open_idx = buf.find(_OPEN_TAG)
                if open_idx != -1:
                    if open_idx > 0:
                        out.append(buf[:open_idx])
                    buf = buf[open_idx + len(_OPEN_TAG) :]
                    self._in_think = True
                else:
                    keep = _longest_suffix_prefix(buf, _OPEN_TAG)
                    if keep:
                        out.append(buf[:-keep])
                        self._carry = buf[-keep:]
                    else:
                        out.append(buf)
                    buf = ""

        return "".join(out)

    def flush(self) -> str:
        """Flush any held non-tag prefix at stream end."""
        if self._in_think or not self._carry:
            self._carry = ""
            return ""
        tail = self._carry
        self._carry = ""
        return tail


class SentenceChunker:
    """Accumulates streamed tokens and flushes speakable clauses for TTS immediately."""

    def __init__(self, min_clause_chars: int = 12, comma_flush_words: int = 10) -> None:
        self.min_clause_chars = min_clause_chars
        self.comma_flush_words = comma_flush_words
        self._buffer = ""

    def reset(self) -> None:
        self._buffer = ""

    def feed(self, delta: str) -> list[str]:
        """Append streamed delta and return any complete clauses ready for TTS."""
        if not delta:
            return []
        self._buffer += delta
        clauses: list[str] = []

        while True:
            match = _TERMINAL_CLAUSE_RE.search(self._buffer)
            if match:
                end_idx = match.end()
                candidate = self._buffer[:end_idx].strip()
                punct = match.group(1)
                strong_terminal = any(c in ".!?\n" for c in punct)
                if candidate and (strong_terminal or len(candidate) >= self.min_clause_chars):
                    clauses.append(candidate)
                    self._buffer = self._buffer[end_idx:].lstrip()
                    continue

            comma_idx = self._buffer.find(",")
            if comma_idx != -1:
                prefix = self._buffer[: comma_idx + 1].strip()
                if len(prefix.split()) >= self.comma_flush_words and len(prefix) >= self.min_clause_chars:
                    clauses.append(prefix)
                    self._buffer = self._buffer[comma_idx + 1 :].lstrip()
                    continue
            break

        return clauses

    def flush(self) -> str | None:
        """Emit remaining buffered text at end-of-stream."""
        tail = self._buffer.strip()
        self._buffer = ""
        return tail or None
