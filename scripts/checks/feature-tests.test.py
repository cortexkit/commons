#!/usr/bin/env python3
"""Self-tests for feature-tests.py."""
import importlib.util
import pathlib
import unittest

spec = importlib.util.spec_from_file_location("features", pathlib.Path(__file__).with_name("feature-tests.py"))
checker = importlib.util.module_from_spec(spec)
spec.loader.exec_module(checker)


def crate(name, features, **turns_on):
    dependencies = [{"name": sibling, "path": f"/{sibling}", "features": names} for sibling, names in turns_on.items()]
    return {"name": name, "features": features, "dependencies": dependencies}


def check(crates, script, exempt=()):
    return list(checker.problems({"packages": crates}, {"CI": ([script], {pair: "a reason" for pair in exempt})}))


class FeatureTests(unittest.TestCase):
    crates = [crate("trust", {"file-store": []}), crate("runner", {"writer": [], "vectors": []})]
    missing = [
        "no test command in CI turns on the feature vectors of runner",
        "no test command in CI turns on the feature writer of runner",
        "no test command in CI turns on the feature file-store of trust",
    ]

    def test_a_feature_that_no_command_turns_on_is_named(self):
        self.assertEqual(check(self.crates, "cargo test --workspace --locked"), self.missing)

    def test_other_commands_and_comments_do_not_count(self):
        script = "# cargo test --workspace --all-features\ncargo clippy --workspace --all-features\n"
        self.assertEqual(check(self.crates, script), self.missing)

    def test_every_way_to_turn_a_feature_on_counts(self):
        for script in (
            "cargo test --workspace --all-features",
            "run_step 'Tests' cargo test --workspace --features writer,vectors,file-store",
            "cargo nextest archive --workspace \\\n    --locked \\\n    --features 'writer vectors trust/file-store'\n;;",
            "run: >-\n  cargo test --locked\n  -p trust -p runner@0.10\n  --features \"trust/file-store,runner/writer\"\n"
            "- run: cargo test -p runner --features vectors",
        ):
            self.assertEqual(check(self.crates, script), [], script)

    def test_a_feature_counts_only_for_the_crates_of_its_command(self):
        script = "cargo test -p trust --features file-store,writer\ncargo test -p runner --features vectors"
        self.assertEqual(check(self.crates, script), [self.missing[1]])

    def test_defaults_and_what_a_sibling_turns_on_need_no_command(self):
        crates = [crate("tokens", {"default": ["claude"], "claude": ["base"], "base": [], "kimi": []}),
                  crate("lease", {"test-support": []}), crate("log", {}, lease=["test-support"])]
        self.assertEqual(check(crates, "cargo test --workspace"),
                         ["no test command in CI turns on the feature kimi of tokens"])

    def test_an_optional_sibling_turns_features_on_only_while_it_is_on(self):
        store, missing = crate("store", {"files": []}), ["no test command in CI turns on the feature files of store"]
        for by_default, name, expected in (
            ([], None, missing), (["store?/files"], None, missing), (["dep:other"], None, missing),
            (["dep:store"], None, []), (["store/files"], None, []), (["base"], None, []),
            (["dep:store"], "disk", missing), (["dep:disk"], "disk", []),
        ):
            app = crate("app", {"default": by_default, "base": ["dep:store"]}, store=["files"])
            app["dependencies"][0].update(optional=True, rename=name)
            script = "cargo test --workspace --features base"
            self.assertEqual(check([store, app], script), expected, (by_default, name))

    def test_an_excuse_counts_only_while_it_is_needed(self):
        crates = [crate("tokens", {"kimi": []})]
        self.assertEqual(check(crates, "", exempt=[("tokens", "kimi")]), [])
        for script, excused in (("cargo test --all-features -p tokens", "kimi"), ("cargo test --all-features -p tokens", "gone")):
            self.assertEqual(check(crates, script, exempt=[("tokens", excused)]),
                             [f"feature-tests.py excuses tokens/{excused} in CI without need"])


if __name__ == "__main__":
    unittest.main()
