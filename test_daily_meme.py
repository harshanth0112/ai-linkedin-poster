import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from PIL import Image

import post
import thumb


class DailyMemeTests(unittest.TestCase):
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
