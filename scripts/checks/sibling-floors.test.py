#!/usr/bin/env python3
"""Self-tests for sibling-floors.py."""
import importlib.util
import pathlib
import unittest

spec = importlib.util.spec_from_file_location("floors", pathlib.Path(__file__).with_name("sibling-floors.py"))
floors = importlib.util.module_from_spec(spec)
spec.loader.exec_module(floors)


def crate(name, version, **needs):
    kinds = {"dev": "dev", "build": "build"}
    dependencies = []
    for key, requirement in needs.items():
        sibling, _, kind = key.partition("__")
        dependencies.append({"name": sibling, "req": requirement, "kind": kinds.get(kind)})
    return {"name": name, "version": version, "dependencies": dependencies}


def check(*crates):
    return list(floors.problems({"packages": list(crates)}))


class SiblingFloors(unittest.TestCase):
    base = crate("base", "0.15.40")

    def test_a_requirement_below_what_a_sibling_needs_is_named(self):
        found = check(self.base, crate("runner", "0.10.53", base="^0.15.40"),
                      crate("kit", "0.19.57", runner="=0.10.53", base="^0.15.38"))
        self.assertEqual(found, ["kit: raise base to 0.15.40; runner 0.10.53 needs it"])

    def test_equal_and_higher_requirements_pass(self):
        for requirement in ("^0.15.40", "^0.15.41"):
            self.assertEqual(check(self.base, crate("runner", "0.10.53", base="^0.15.40"),
                                   crate("kit", "0.19.57", runner="=0.10.53", base=requirement)), [])

    def test_an_older_admitted_sibling_may_need_less(self):
        # A consumer can still resolve runner 0.10.51, so the lower requirement on base is usable.
        self.assertEqual(check(self.base, crate("runner", "0.10.53", base="^0.15.40"),
                               crate("routing", "0.10.4", runner="^0.10.51", base="^0.15.0")), [])

    def test_development_dependencies_do_not_count(self):
        self.assertEqual(check(self.base, crate("runner", "0.10.53", base="^0.15.40"),
                               crate("kit", "0.19.57", runner="=0.10.53", base__dev="^0.15.38")), [])


if __name__ == "__main__":
    unittest.main()
