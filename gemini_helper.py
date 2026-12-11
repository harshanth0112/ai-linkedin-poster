"""Process-scoped provider health and bounded text generation."""
import os
import re
import time
from email.utils import parsedate_to_datetime

import requests


class ProviderHealth:
    def __init__(self):
        self.blocked = {}
        self.missing = set()

    def available(self, provider, model):
        return (provider, model) not in self.missing and time.monotonic() >= self.blocked.get(provider, 0)

    def failed(self, provider, model, status, retry_after=None):
        if status == 404:
            self.missing.add((provider, model))
        elif status == 429:
            try:
                delay = float(retry_after)
            except (TypeError, ValueError):
                try:
                    delay = parsedate_to_datetime(retry_after).timestamp() - time.time()
                except (TypeError, ValueError, OverflowError):
                    delay = 60
            self.blocked[provider] = time.monotonic() + max(1, delay)
        elif status is None or status in (401, 403) or status >= 500:
            self.blocked[provider] = float("inf")


HEALTH = ProviderHealth()
GROQ_MODELS = ["qwen/qwen3.8-27b"]
GEMINI_MODELS = ["gemini-3.5-flash"]
_groq_catalog = None
_text_deadline = None


def _request(method, provider, model, url, deadline, **kwargs):
    remaining = deadline - time.monotonic()
    if remaining <= 0 or not HEALTH.available(provider, model):
        return None
    try:
        response = method(url, timeout=(min(1, remaining / 3), min(7, remaining * 2 / 3)),
                          allow_redirects=False, **kwargs)
    except requests.RequestException as error:
        HEALTH.failed(provider, model, None)
        print(f"{provider}: {type(error).__name__}")
        return None
    if response.status_code == 200:
        return response
    HEALTH.failed(provider, model, response.status_code, response.headers.get("Retry-After"))
    print(f"{provider}: HTTP {response.status_code}")
    return None


def _models(name, defaults):
    return [value.strip() for value in os.getenv(name, ",".join(defaults)).split(",") if value.strip()]


def call_gemini(prompt, json_mode=False, response_schema=None):
    """Legacy entry point. Prefer an active Groq model, then Gemini."""
    global _groq_catalog, _text_deadline
    if _text_deadline is None:
        _text_deadline = time.monotonic() + 20
    key = os.getenv("GROQ_API_KEY")
    if key:
        headers = {"Authorization": f"Bearer {key}"}
        if _groq_catalog is None:
            catalog = _request(requests.get, "Groq", "catalog", "https://api.groq.com/openai/v1/models",
                               _text_deadline, headers=headers)
            try:
                _groq_catalog = {item["id"] for item in catalog.json()["data"] if item.get("active", True)} if catalog is not None else set()
            except (ValueError, KeyError, TypeError):
                _groq_catalog = set()
        for model in _models("GROQ_MODELS", GROQ_MODELS):
            if model not in _groq_catalog:
                continue
            body = {"model": model, "messages": [{"role": "user", "content": prompt}],
                    "max_completion_tokens": 1500, "reasoning_effort": "none"}
            if json_mode:
                body["response_format"] = {"type": "json_object"}
            response = _request(requests.post, "Groq", model, "https://api.groq.com/openai/v1/chat/completions",
                                _text_deadline, headers=headers, json=body)
            if response is not None:
                try:
                    text = re.sub(r"<think>.*?</think>", "", response.json()["choices"][0]["message"]["content"],
                                  flags=re.DOTALL).strip()
                    if text:
                        print(f"Text from Groq ({model})")
                        return text
                except (ValueError, KeyError, TypeError, IndexError):
                    HEALTH.failed("Groq", model, 503)
    key = os.getenv("GEMINI_API_KEY") or os.getenv("GEMINI_API_KEYS", "").split(",")[0].strip()
    if key:
        for model in _models("GEMINI_MODELS", GEMINI_MODELS):
            body = {"contents": [{"parts": [{"text": prompt}]}],
                    "generationConfig": {"maxOutputTokens": 1800}}
            if json_mode:
                body["generationConfig"]["responseMimeType"] = "application/json"
                if response_schema is not None:
                    body["generationConfig"]["responseJsonSchema"] = response_schema
            response = _request(requests.post, "Gemini", model,
                                f"https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent",
                                _text_deadline, headers={"x-goog-api-key": key}, json=body)
            if response is not None:
                try:
                    parts = response.json()["candidates"][0]["content"]["parts"]
                    text = "".join(part.get("text", "") for part in parts if not part.get("thought")).strip()
                    if text:
                        print(f"Text from Gemini ({model})")
                        return text
                except (ValueError, KeyError, TypeError, IndexError):
                    HEALTH.failed("Gemini", model, 503)
    raise RuntimeError("Text generation unavailable or budget exhausted")
