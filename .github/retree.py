"""The catalogue in assets/plugins with each named plugin's tree as its own main holds it, pinned again."""
import hashlib, io, pathlib, re, shutil, subprocess, sys, tarfile, urllib.request

catalogue = pathlib.Path("assets/plugins").resolve()
pins = catalogue / "bundle/bundle.toml"
text = pins.read_text()
for named in sys.argv[1:]:
    one, revision = named.split("=")
    raw = urllib.request.urlopen(f"https://codeload.github.com/lemonfiber-plugins/{one}/tar.gz/{revision}").read()
    tree = catalogue / "bundle/plugins" / one
    held = {at.name for at in tree.iterdir()}
    shutil.rmtree(tree)
    with tarfile.open(fileobj=io.BytesIO(raw)) as packed:
        for member in packed.getmembers():
            inner = member.name.partition("/")[2]
            if member.isfile() and inner.split("/")[0] in held:
                at = tree / inner
                at.parent.mkdir(parents=True, exist_ok=True)
                at.write_bytes(packed.extractfile(member).read())
    said = subprocess.run([sys.executable, "registry/tree.py", str(tree)], cwd=catalogue, capture_output=True, text=True)
    assert said.returncode == 0, said.stderr + said.stdout
    new = {"revision": revision, "manifest": "sha256:" + hashlib.sha256((tree / "plugin.toml").read_bytes()).hexdigest(), "tree": re.findall(r"sha256:[0-9a-f]{64}", said.stdout)[-1]}
    start = re.search(rf'(?m)^id\s+=\s+"{one}"$', text).start()
    for field, value in new.items():
        text = text[:start] + re.sub(rf'(?m)^({field}\s+=\s+)"[^"]+"$', rf'\1"{value}"', text[start:], count=1)
    released = urllib.request.urlopen(f"https://raw.githubusercontent.com/lemonfiber-plugins/{one}/{revision}/.github/workflows/release.yml").read().decode()
    signer = re.search(r"lemonfiber/spec/(\.github/workflows/adapter-release\.yml@[0-9a-f]{40})", released)[1]
    text = text[:start] + re.sub(r'(?m)^(subject\s+=\s+"https://github\.com/lemonfiber/spec/)[^"]+"$', lambda held: held[1] + signer + '"', text[start:], count=1)
    print(one, new, signer)
pins.write_text(text)
