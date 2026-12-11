import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from PIL import Image

import post
import thumb


class DailyMemeTests(unittest.TestCase):
    def test_news_card_is_rejected_in_favor_of_workplace_meme(self):
        news_card = {"tone": "funny", "line1_who": "Anthropic", "line2_who": "Timeline",
                     "line1": "A new lab", "line2": "Opening next year", "scene": "A glowing orb"}
        workplace = {"tone": "funny", "line1_who": "Engineering", "line2_who": "Operations",
                     "line1": "The prototype is ready", "line2": "Great, meet our filing cabinet",
                     "scene": "An engineer winces at an overflowing cabinet in a civic office"}
        article = {"title": "Anthropic plans India lab", "summary": "The lab will work with public agencies."}
        with patch.object(post, "poster_style", return_value="meme"), patch.object(
            post, "call_gemini", return_value=post.json.dumps({"concepts": [news_card, workplace]})
        ):
            self.assertEqual(post.write_poster_captions(article)["line2"], workplace["line2"])

    def test_reservation_is_exclusive_and_survives_second_attempt(self):
        with tempfile.TemporaryDirectory() as directory, patch.dict(post.os.environ, {"GITHUB_ACTIONS": "false"}):
            path = Path(directory) / ".linkedin-publish-2026-12-04"
            post.save_reservation(path, "2026-12-04")
            with self.assertRaises(FileExistsError):
                post.save_reservation(path, "2026-12-04")
            self.assertEqual(path.read_text(), "2026-12-04")

    def test_meme_uses_story_scene_and_square_export(self):
        captions = {"tone": "funny", "scene": "A toy train faced with a mountain of forms",
                    "line1": "The demo ran on one laptop",
                    "line2": "Production asked for a freight train"}
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "meme.jpg"
            with patch.object(thumb, "_ai_image", return_value=Image.new("RGB", (1200, 1200))) as generate:
                thumb.make_image("generic prompt", path=path, captions=captions)
            self.assertIn(captions["scene"], generate.call_args.args[0])
            with Image.open(path) as meme:
                self.assertEqual(meme.size, (1080, 1080))
