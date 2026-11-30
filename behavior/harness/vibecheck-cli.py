#!/usr/bin/env python3
"""Runs this copy's vibecheck binary once, on one input, in a throwaway repo.

The input says which arguments to pass and what vibecheck.toml the repo has.
Prints what a user would see: the exit code, stdout, stderr, and the files
vibecheck wrote under .vibecheck/. Paths to the throwaway repo are replaced
with <repo>, since the repo lives somewhere new each run.
"""

import json
import os
import subprocess
import sys
import tempfile

CONFIGS = {
    "none": None,
    "passing": 'version = 0\n[[check]]\nid = "c"\nkind = "test"\nrun = "exit {code}"\nrequired = true\ntimeout_secs = {timeout}\n',
    "optional": 'version = 0\n[[check]]\nid = "c"\nkind = "test"\nrun = "exit {code}"\nrequired = false\ntimeout_secs = {timeout}\n',
    "two": 'version = 0\nparallel = 2\n[[check]]\nid = "a"\nkind = "test"\nrun = "exit {code}"\nrequired = true\n[[check]]\nid = "b"\nkind = "lint"\nrun = "true"\nrequired = true\nlocks = ["x"]\n',
    "unknown-key": 'version = 0\ncolour = "blue"\n',
    "bad-version": "version = 9\n",
    "parallel-zero": 'version = 0\nparallel = 0\n[[check]]\nid = "c"\nkind = "test"\nrun = "true"\nrequired = true\n',
    "not-toml": "version = = 0\n",
}


def on_terminal(argv, cwd, env):
    """Runs argv with stdout and stderr on a pseudo-terminal, as a person sees it."""
    import pty
    import select

    leader, follower = pty.openpty()
    proc = subprocess.Popen(argv, cwd=cwd, env=env, stdin=subprocess.DEVNULL, stdout=follower, stderr=follower)
    os.close(follower)
    out = b""
    while True:
        ready, _, _ = select.select([leader], [], [], 60)
        if not ready:
            proc.kill()
            break
        try:
            chunk = os.read(leader, 65536)
        except OSError:
            break
        if not chunk:
            break
        out += chunk
    proc.wait(timeout=60)
    os.close(leader)
    return subprocess.CompletedProcess(argv, proc.returncode, out.replace(b"\r\n", b"\n"), b"")


def main():
    spec = json.load(open(os.environ["VIBECHECK_BEHAVIOR_INPUT"]))
    binary = os.path.join(os.getcwd(), "target", "release", "vibecheck")
    with tempfile.TemporaryDirectory() as tmp:
        repo = os.path.join(tmp, "repo")
        home = os.path.join(tmp, "home")
        os.makedirs(repo)
        os.makedirs(home)
        git_env = {
            "PATH": os.environ["PATH"],
            "HOME": home,
            "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@example.com",
            "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@example.com",
            "GIT_AUTHOR_DATE": "2026-01-01T00:00:00Z", "GIT_COMMITTER_DATE": "2026-01-01T00:00:00Z",
        }

        def git(*args):
            subprocess.run(["git", "-C", repo, *args], env=git_env, check=True, capture_output=True)

        git("init", "-q", "-b", "main")
        with open(os.path.join(repo, "README"), "w") as f:
            f.write("hello\n")
        template = CONFIGS[spec["config"]]
        if template is not None:
            with open(os.path.join(repo, "vibecheck.toml"), "w") as f:
                f.write(template.format(code=spec["code"], timeout=spec["timeout"]))
        git("add", "-A")
        git("commit", "-q", "-m", "base")
        if spec.get("dirty"):
            with open(os.path.join(repo, "README"), "a") as f:
                f.write("dirty\n")
        if spec.get("tty"):
            run = on_terminal([binary, *spec["args"]], repo, {**git_env, "TERM": spec["tty"]})
        else:
            run = subprocess.run(
                [binary, *spec["args"]], cwd=repo, env=git_env, capture_output=True, timeout=60,
            )
        clean = lambda b: b.decode("utf-8", "replace").replace(tmp, "<tmp>").splitlines()
        written = []
        for root, _, files in os.walk(os.path.join(repo, ".vibecheck")):
            for name in files:
                written.append(os.path.relpath(os.path.join(root, name), repo))
        print(json.dumps({
            "exit": run.returncode,
            "stdout": clean(run.stdout),
            "stderr": clean(run.stderr),
            "wrote": sorted(written),
        }))


main()
