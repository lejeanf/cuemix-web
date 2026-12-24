import copy
import pathlib
import sys

import yaml

ROOT = pathlib.Path(__file__).resolve().parents[2] / ".github" / "workflows"

def load():
    return {name: yaml.safe_load((ROOT / f"{name}.yml").read_text()) for name in ("ci", "release")}

def as_list(value):
    return [value] if isinstance(value, str) else list(value or [])

def problems(flows):
    found = []
    ci = flows["ci"]["jobs"]
    release = flows["release"]["jobs"]

    docker = release["docker"]
    for job in ("sign", "publish"):
        if job not in as_list(docker.get("needs")):
            found.append(f"release.yml: docker does not need {job}")
    if docker.get("environment") != "release":
        found.append("release.yml: docker is not behind the release environment")
    for name, job in release.items():
        pushes = job.get("permissions", {}).get("packages") == "write"
        if pushes and job.get("environment") != "release":
            found.append(f"release.yml: {name} can push packages without the release environment")

    if release.get("sign", {}).get("environment") != "release":
        found.append("release.yml: sign is not behind the release environment")

    if "ci-ok" not in as_list(ci.get("release-tag", {}).get("needs")):
        found.append("ci.yml: release-tag does not need CI passed")

    gate = ci["ci-ok"]
    for name in ci:
        if name not in ("ci-ok", "release-tag") and name not in as_list(gate.get("needs")):
            found.append(f"ci.yml: CI passed does not need {name}")
    if gate.get("name") != "CI passed" or gate.get("if") != "always()":
        found.append("ci.yml: ci-ok must be named 'CI passed' and always run")
    for required in ("security", "package", "smoke"):
        if required not in ci:
            found.append(f"ci.yml: no {required} job")
    if ci.get("security", {}).get("uses") != "./.github/workflows/security.yml":
        found.append("ci.yml: security does not call security.yml")
    installs = ci.get("smoke", {}).get("strategy", {}).get("matrix", {}).get("install", [])
    if sorted(installs) != ["deb", "docker", "linux", "proxmox"]:
        found.append(f"ci.yml: smoke covers {installs}, not the four installs")
    return found

MUTATIONS = {
    "docker-before-publish": lambda f: f["release"]["jobs"]["docker"].update(needs=["binaries"]),
    "docker-without-approval": lambda f: f["release"]["jobs"]["docker"].pop("environment", None),
    "security-not-required": lambda f: f["ci"]["jobs"]["ci-ok"]["needs"].remove("security"),
    "smoke-not-required": lambda f: f["ci"]["jobs"]["ci-ok"]["needs"].remove("smoke"),
    "install-not-smoked": lambda f: f["ci"]["jobs"]["smoke"]["strategy"]["matrix"]["install"].remove("deb"),
    "tag-before-ci-passed": lambda f: f["ci"]["jobs"]["release-tag"].pop("needs"),
    "signing-without-approval": lambda f: f["release"]["jobs"]["sign"].pop("environment", None),
}

def main():
    flows = load()
    found = problems(flows)
    for line in found:
        print(f"FAIL  {line}")
    if found:
        sys.exit(1)
    print(f"ok    {len(flows['ci']['jobs'])} CI jobs and {len(flows['release']['jobs'])} release jobs gated")
    survivors = 0
    for name, mutate in MUTATIONS.items():
        broken = copy.deepcopy(flows)
        mutate(broken)
        if problems(broken):
            print(f"caught    {name}")
        else:
            print(f"SURVIVED  {name}")
            survivors += 1
    sys.exit(1 if survivors else 0)

main()
