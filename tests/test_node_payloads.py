from __future__ import annotations

import unittest

from saber_foundry.types import PayloadError, build_node_schema


class NodePayloadBidirectionalTest(unittest.TestCase):
    def setUp(self) -> None:
        self.schema = build_node_schema(
            (
                ("flag", "bool"),
                ("count", "int"),
                ("ratio", "float"),
                ("label", "string"),
                ("blob", "bytes"),
                ("items", "list<map<string, int>>"),
                ("payload", "any"),
            ),
            (
                ("out_flag", "bool"),
                ("out_items", "list<string>"),
                ("out_map", "map<string, list<bytes>>"),
                ("out_any", "any"),
            ),
        )

    def test_host_encode_inputs_worker_decode_inputs_roundtrip(self) -> None:
        values = (
            True,
            7,
            1.25,
            "hello",
            b"\x00\xff",
            [{"a": 1, "b": 2}, {"empty": 0}],
            {"nested": [None, True, 3, "x", {"k": 1.5}]},
        )
        bytes_ = self.schema.encode_inputs(values)
        self.assertEqual(self.schema.decode_inputs(bytes_), values)

    def test_worker_encode_outputs_host_decode_outputs_roundtrip(self) -> None:
        values = (
            False,
            ["a", "b"],
            {"k": [b"x", b""], "z": []},
            {"mixed": [[1, 2], {"flag": False}]},
        )
        bytes_ = self.schema.encode_outputs(values)
        self.assertEqual(self.schema.decode_outputs(bytes_), values)

    def test_output_count_and_type_validation(self) -> None:
        with self.assertRaisesRegex(PayloadError, "produces 4 output value"):
            self.schema.encode_outputs((False,))
        with self.assertRaisesRegex(PayloadError, "expects bool"):
            self.schema.encode_outputs((1, [], {}, {"ok": True}))

    def test_input_count_and_canonical_scalar_validation(self) -> None:
        with self.assertRaisesRegex(PayloadError, "expects 7 input value"):
            self.schema.encode_inputs((True,))
        with self.assertRaisesRegex(PayloadError, "expects int"):
            self.schema.encode_inputs(
                (True, True, 1.0, "x", b"", [], {})
            )
        with self.assertRaisesRegex(PayloadError, "expects string"):
            self.schema.encode_inputs(
                (True, 1, 1.0, 3, b"", [], {})
            )

    def test_any_rejects_non_canonical_values(self) -> None:
        with self.assertRaisesRegex(PayloadError, "not JSON-compatible"):
            self.schema.encode_inputs(
                (True, 1, 1.0, "x", b"", [], object())
            )


if __name__ == "__main__":
    unittest.main()
