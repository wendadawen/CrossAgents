#!/usr/bin/env python3
"""Runs the Rust tests a change calls for, for the checks in crossagents.toml.

    python3 scripts/rust-tests.py unit         # the unit tests (lib and bin targets)
    python3 scripts/rust-tests.py integration  # the tests/ targets and the doc tests
    python3 scripts/rust-tests.py ... --dry-run  # print the cargo commands, run nothing

Which crates: the ones the change touched, and every workspace crate that depends on them
(normal, dev or build dependency), so a change to a crate also tests what uses it. The change
is what CrossAgents passes to its checks in CROSSAGENTS_CHANGED_FILES (one path per line,
relative to the checkout). When that is unset (not known), or a change touches the whole
workspace (Cargo.toml, Cargo.lock, .cargo, the toolchain file, crossagents.toml, this
script), every crate is tested: never fewer tests than the change needs.

`unit` plus `integration` together are `cargo test --workspace` for the crates they pick.
"""

# Every cargo here is the CrossAgents shim in a run worktree, and the check that runs this
# script already holds the build directory: the lock's handle is inherited, and the shim
# takes it as held only when it gets that handle too. Python closes inherited handles in its
# children unless told not to (`close_fds=False`); without it every cargo here waited for the
# lock its own check held, and timed out.

import json
import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# A change to one of these is a change to every crate.
WHOLE_WORKSPACE = (
    "Cargo.toml",
    "Cargo.lock",
    ".cargo",
    "rust-toolchain",
    "rust-toolchain.toml",
    "crossagents.toml",
    "scripts/rust-tests.py",
)


def under(path, prefix):
    return path == prefix or path.startswith(prefix + "/")


def metadata():
    out = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps"],
        cwd=ROOT,
        check=True,
        stdout=subprocess.PIPE,
        close_fds=False,
    ).stdout
    return json.loads(out)


def members(meta):
    """Each workspace crate: its name, its directory relative to the root, whether it has a
    library (doc tests need one), and the workspace crates it depends on."""
    root = Path(meta["workspace_root"]).resolve()
    ids = set(meta["workspace_members"])
    crates = {}
    for package in meta["packages"]:
        if package["id"] not in ids:
            continue
        directory = Path(package["manifest_path"]).resolve().parent.relative_to(root)
        crates[package["name"]] = {
            "dir": directory.as_posix(),
            "lib": any("lib" in t["kind"] or "proc-macro" in t["kind"] for t in package["targets"]),
            "deps": {d["name"] for d in package["dependencies"]},
        }
    for crate in crates.values():
        crate["deps"] &= set(crates)
    return crates


def changed_files():
    """The change's files, or None when it is not known."""
    listed = os.environ.get("CROSSAGENTS_CHANGED_FILES")
    if listed is None:
        return None
    return [line.strip().replace("\\", "/") for line in listed.splitlines() if line.strip()]


def picked(crates, files):
    """The crates `files` call for, with everything that depends on them; all of them when
    the change is not known or touches the whole workspace."""
    if files is None:
        return set(crates), "the change is not known (CROSSAGENTS_CHANGED_FILES unset)"
    for path in files:
        for whole in WHOLE_WORKSPACE:
            if under(path, whole):
                return set(crates), "{} changed".format(path)
    touched = set()
    for path in files:
        owners = [name for name, c in crates.items() if under(path, c["dir"])]
        if owners:
            # The innermost crate owns the file.
            touched.add(max(owners, key=lambda name: len(crates[name]["dir"])))
        elif under(path, "crates"):
            # Under crates/ but in no crate: cannot tell what it affects.
            return set(crates), "{} is in no crate".format(path)
    users = {name: set() for name in crates}
    for name, crate in crates.items():
        for dep in crate["deps"]:
            users[dep].add(name)
    picked = set()
    todo = list(touched)
    while todo:
        name = todo.pop()
        if name in picked:
            continue
        picked.add(name)
        todo.extend(users[name] - picked)
    return picked, "changed: {}".format(", ".join(sorted(touched)) or "no crate")


def commands(kind, crates, names):
    packages = []
    for name in sorted(names):
        packages += ["-p", name]
    if kind == "unit":
        return [["cargo", "test"] + packages + ["--lib", "--bins"]]
    runs = [["cargo", "test"] + packages + ["--test", "*"]]
    libs = []
    for name in sorted(n for n in names if crates[n]["lib"]):
        libs += ["-p", name]
    if libs:
        runs.append(["cargo", "test"] + libs + ["--doc"])
    return runs


def main(argv):
    args = [a for a in argv if a != "--dry-run"]
    dry = len(args) != len(argv)
    if len(args) != 1 or args[0] not in ("unit", "integration"):
        print(__doc__.strip(), file=sys.stderr)
        return 2
    kind = args[0]
    crates = members(metadata())
    names, why = picked(crates, changed_files())
    if not names:
        print("rust-tests: no Rust crate changed ({}); nothing to test".format(why))
        return 0
    if len(names) == len(crates):
        print("rust-tests: every crate ({})".format(why))
    else:
        print("rust-tests: {} of {} crates ({})".format(len(names), len(crates), why))
    for command in commands(kind, crates, names):
        print("$ " + " ".join("'*'" if part == "*" else part for part in command), flush=True)
        if dry:
            continue
        code = subprocess.run(command, cwd=ROOT, close_fds=False).returncode
        if code != 0:
            return code
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
