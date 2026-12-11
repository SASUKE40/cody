"""Offline checks for Harbor results. Run with python3 -m unittest discover eval/compare."""
from pathlib import Path
from tempfile import TemporaryDirectory
import json
import unittest

from report import compare


class Comparison(unittest.TestCase):
    def test_matched_results(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            for i in range(30):
                for agent in ["cody", "pi"]:
                    for sample in range(3):
                        folder = root / f"{agent}-{i}-{sample}"
                        (folder / "agent").mkdir(parents=True)
                        data = {
                            "task_name": str(i), "task_checksum": str(i),
                            "agent_info": {"name": agent},
                            "verifier_result": {"rewards": {"reward": int(sample == 0)}},
                            "agent_execution": {
                                "started_at": "2026-01-01T00:00:00+00:00",
                                "finished_at": "2026-01-01T00:00:05+00:00",
                            },
                            "agent_result": {"n_input_tokens": 10, "n_output_tokens": 5,
                                             "cost_usd": 1 if agent == "pi" else None},
                        }
                        (folder / "result.json").write_text(json.dumps(data))
                        result = {"source_call_id": "tool", "extra": {"is_error": sample != 2}}
                        steps = [{"observation": {"results": [result]}}]
                        (folder / "agent/trajectory.json").write_text(json.dumps({"steps": steps}))

            stats = compare(root)
            self.assertEqual(stats["pi"]["passed"], 30)
            self.assertEqual(stats["pi"]["mean_tokens"], 15)
            self.assertEqual(stats["pi"]["mean_seconds"], 5)
            self.assertEqual(stats["pi"]["usd_per_success"], 3)
            self.assertIsNone(stats["cody"]["usd_per_success"])
            self.assertEqual(stats["cody"]["success_after_tool_error"], 0.5)
            data["task_checksum"] = "different task"
            (folder / "result.json").write_text(json.dumps(data))
            with self.assertRaises(ValueError):
                compare(root)
            (folder / "result.json").unlink()
            with self.assertRaises(ValueError):
                compare(root)
