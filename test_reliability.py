import os
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

import requests
from PIL import Image

import gemini_helper as llm
import post
import thumb


class ReliabilityTests(unittest.TestCase):
    def test_gemini_caption_uses_schema_and_excludes_thought_parts(self):
        schema = {"type": "object", "required": ["post", "image_prompt"]}
        reply = Mock(status_code=200)
        reply.json.return_value = {"candidates": [{"content": {"parts": [
            {"thought": True, "text": "Not the caption"},
            {"text": '{"post":"Real caption",'},
            {"text": '"image_prompt":"An illustration"}'},
        ]}}]}
        with patch.dict(os.environ, {"GEMINI_API_KEY": "fixture"}, clear=True), patch.multiple(
            llm, HEALTH=llm.ProviderHealth(), _text_deadline=None
        ), patch.object(llm.requests, "post", return_value=reply) as request:
            self.assertEqual(llm.call_gemini("caption", json_mode=True, response_schema=schema),
                             '{"post":"Real caption","image_prompt":"An illustration"}')
            self.assertEqual(request.call_args.kwargs["json"]["generationConfig"]["responseJsonSchema"], schema)

    def test_existing_reservation_short_circuits_before_feeds_or_publish(self):
        with patch.object(post, "is_dry_run", return_value=False), patch.object(post, "preflight"), patch.object(
            post.Path, "exists", return_value=True
        ), patch.object(post, "write_run_report") as report, patch.object(post, "get_trending") as fetch, patch.object(
            post, "publish"
        ) as publish:
            self.assertEqual(post.main(), 0)
            report.assert_called_once_with("already_reserved")
            fetch.assert_not_called()
            publish.assert_not_called()

    def test_expired_token_never_reaches_network(self):
        with patch.dict(os.environ, {"LINKEDIN_TOKEN": "fixture", "LINKEDIN_AUTHOR": "urn:li:person:1",
                                     "LINKEDIN_TOKEN_EXPIRES_AT": "2000-01-01T00:00:00+00:00"}), patch(
            "post.requests.get"
        ) as request:
            with self.assertRaisesRegex(RuntimeError, "expired"):
                post.preflight()
            request.assert_not_called()

    def test_model_404_does_not_disable_other_models(self):
        health = llm.ProviderHealth()
        health.failed("Groq", "retired", 404)
        self.assertFalse(health.available("Groq", "retired"))
        self.assertTrue(health.available("Groq", "current"))

    def test_quota_cooldown_uses_retry_after(self):
        health = llm.ProviderHealth()
        with patch("gemini_helper.time.monotonic", side_effect=[10, 39, 40]):
            health.failed("Groq", "model", 429, "30")
            self.assertFalse(health.available("Groq", "other"))
            self.assertTrue(health.available("Groq", "other"))

    def test_groq_503_fails_over_and_circuit_stays_open(self):
        catalog = Mock(status_code=200)
        catalog.json.return_value = {"data": [{"id": "qwen/qwen3.8-27b"}]}
        unavailable = Mock(status_code=503, headers={})
        gemini = Mock(status_code=200)
        gemini.json.return_value = {"candidates": [{"content": {"parts": [{"text": "draft"}]}}]}
        with patch.dict(os.environ, {"GROQ_API_KEY": "fixture", "GEMINI_API_KEY": "fixture"}, clear=True), patch.multiple(
            llm, HEALTH=llm.ProviderHealth(), _groq_catalog=None, _text_deadline=None
        ), patch.object(llm.requests, "get", return_value=catalog), patch.object(
            llm.requests, "post", side_effect=[unavailable, gemini, gemini]
        ) as request:
            self.assertEqual(llm.call_gemini("caption"), "draft")
            self.assertEqual(llm.call_gemini("meme"), "draft")
            self.assertEqual(sum("groq.com" in call.args[0] for call in request.call_args_list), 1)

    def test_timeout_opens_provider_circuit(self):
        request = Mock(side_effect=requests.Timeout)
        with patch.object(llm, "HEALTH", llm.ProviderHealth()):
            for _ in range(2):
                self.assertIsNone(llm._request(request, "Groq", "model", "https://example.com", time.monotonic() + 2))
        request.assert_called_once()

    def test_pillow_fallback_produces_valid_jpeg(self):
        with tempfile.TemporaryDirectory() as directory, patch.object(thumb, "_cloudflare", return_value=None):
            path = Path(directory) / "poster.jpg"
            thumb.make_image("prompt", headline="A new chapter for local AI", path=path)
            with Image.open(path) as poster:
                self.assertEqual(poster.format, "JPEG")
                poster.verify()
