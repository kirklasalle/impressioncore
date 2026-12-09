"""Quick test of Ollama connectivity and llama3.2:3b availability."""
import pytest
import requests


@pytest.mark.integration
def test_ollama_api_reachable():
    """Check that the Ollama API is running and responding."""
    try:
        response = requests.get("http://localhost:11434/api/tags", timeout=5)
    except Exception as exc:
        pytest.skip(f"Ollama API unreachable: {exc}")
    if response.status_code != 200:
        pytest.skip(f"Ollama API unavailable (HTTP {response.status_code})")
    models = response.json()
    assert "models" in models


@pytest.mark.integration
def test_ollama_llama32_generation():
    """Generate a short response with llama3.2:3b."""
    try:
        tags_resp = requests.get("http://localhost:11434/api/tags", timeout=5)
    except Exception as exc:
        pytest.skip(f"Ollama API unreachable: {exc}")
    if tags_resp.status_code != 200:
        pytest.skip(f"Ollama API unavailable (HTTP {tags_resp.status_code})")

    payload = {
        "model": "llama3.2:3b",
        "prompt": "Hello! Can you introduce yourself briefly?",
        "stream": False,
    }
    response = requests.post(
        "http://localhost:11434/api/generate", json=payload, timeout=30
    )
    assert response.status_code == 200
    result = response.json()
    assert "response" in result
