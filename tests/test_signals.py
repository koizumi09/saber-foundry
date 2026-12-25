from __future__ import annotations

import json
import tempfile
import unittest
from pathlib import Path

from saber_foundry.signals import load_graph_signals


class SignalsSidecarTest(unittest.TestCase):
    def test_loads_typed_zero_output_and_legacy_signals(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            graph = Path(tmp) / "flow.excalidraw"
            graph.write_text("{}", encoding="utf-8")
            (Path(tmp) / "flow.signals").write_text(
                json.dumps(
                    {
                        "version": 1,
                        "signals": [
                            {
                                "id": "sig-order",
                                "name": "order_ready",
                                "outputs": [
                                    {"name": "order", "type": "int"},
                                    {"name": "total", "type": "float"},
                                ],
                                "passthrough": True,
                            },
                            {
                                "id": "sig-ping",
                                "name": "ping",
                                "outputs": [],
                            },
                            {
                                "id": "sig-legacy",
                                "name": "legacy",
                            },
                        ],
                    }
                ),
                encoding="utf-8",
            )
            signals, diagnostics = load_graph_signals(graph)
            self.assertEqual(diagnostics, [])
            self.assertEqual(
                [output.name for output in signals["sig-order"].outputs],
                ["order", "total"],
            )
            self.assertTrue(signals["sig-order"].passthrough)
            self.assertEqual(signals["sig-ping"].outputs, ())
            self.assertEqual(signals["sig-legacy"].outputs[0].name, "payload")
            self.assertEqual(signals["sig-legacy"].outputs[0].type, "any")

    def test_reports_bad_signals_files(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            graph = Path(tmp) / "flow.excalidraw"
            graph.write_text("{}", encoding="utf-8")
            (Path(tmp) / "flow.signals").write_text("{bad", encoding="utf-8")
            signals, diagnostics = load_graph_signals(graph)
            self.assertEqual(signals, {})
            self.assertTrue(any(d.code == "signals-invalid" for d in diagnostics))

            (Path(tmp) / "flow.signals").write_text(
                json.dumps(
                    {
                        "version": 1,
                        "signals": [
                            {"id": "s1", "name": "dup"},
                            {"id": "s2", "name": "dup"},
                            {"id": "s3", "name": "bad", "outputs": "nope"},
                        ],
                    }
                ),
                encoding="utf-8",
            )
            signals, diagnostics = load_graph_signals(graph)
            codes = [d.code for d in diagnostics]
            self.assertIn("signals-duplicate", codes)
            self.assertIn("signals-invalid", codes)


if __name__ == "__main__":
    unittest.main()
