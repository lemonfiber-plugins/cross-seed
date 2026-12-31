import json, secrets, subprocess, sys, time, urllib.request, urllib.error

KIND, IMAGE, PORT = sys.argv[1], sys.argv[2], int(sys.argv[3])
BASE = f"http://127.0.0.1:{PORT}"
TICK = 10_000_000


def auth(token=None, device="Laptop"):
    said = f'MediaBrowser Client="Probe", Device="{device}", DeviceId="{device}-1", Version="1.0"'
    if token:
        said += f', Token="{token}"'
    heads = {"Authorization": said, "X-Emby-Authorization": said}
    if token:
        heads["X-Emby-Token"] = token
    return heads


def ask(method, path, body=None, token=None, device="Laptop", quiet=False):
    data = json.dumps(body).encode() if body is not None else (b"" if method == "POST" else None)
    heads = auth(token, device) | {"Content-Type": "application/json"}
    req = urllib.request.Request(BASE + path, data=data, method=method, headers=heads)
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            raw = r.read()
            return r.status, (json.loads(raw) if raw[:1] in (b"[", b"{") else raw[:80])
    except urllib.error.HTTPError as e:
        if not quiet:
            print("  !", method, path.split("?")[0], e.code, e.read()[:120])
        return e.code, None
    except Exception as e:
        return 0, str(e)


def up():
    for _ in range(120):
        code, body = ask("GET", "/System/Info/Public", quiet=True)
        ready, _ = ask("GET", "/Users/Public", quiet=True)
        if code == 200 and isinstance(body, dict) and body.get("Version") and ready == 200:
            return body
        time.sleep(2)
    sys.exit("never up")


def docker(*a):
    return subprocess.run(["docker", *a], capture_output=True, text=True)


docker("run", "-d", "--name", KIND, "-p", f"127.0.0.1:{PORT}:8096", "-v", "/tmp/films:/films:ro", IMAGE)
print(KIND, up().get("Version"))
time.sleep(5)
owner_pw, ana_pw = secrets.token_urlsafe(12), secrets.token_urlsafe(12)
print("startup",
      ask("POST", "/Startup/Configuration", {"UICulture": "en-US", "MetadataCountryCode": "US", "PreferredMetadataLanguage": "en"})[0],
      ask("GET", "/Startup/User")[0],
      ask("POST", "/Startup/User", {"Name": "owner", "Password": owner_pw})[0],
      ask("POST", "/Startup/RemoteAccess", {"EnableRemoteAccess": True, "EnableAutomaticPortMapping": False})[0],
      ask("POST", "/Startup/Complete")[0])


def sign(name, pw, device):
    for one in (pw, ""):
        code, got = ask("POST", "/Users/AuthenticateByName", {"Username": name, "Pw": one}, device=device)
        if code == 200:
            return got["User"]["Id"], got["AccessToken"]
    sys.exit(f"{name} not signed in")


owner, ot = sign("owner", owner_pw, "Laptop")
print("library", ask("POST", "/Library/VirtualFolders?name=Films&collectionType=movies&refreshLibrary=true", {
    "LibraryOptions": {"PathInfos": [{"Path": "/films"}], "TypeOptions": [{"Type": "Movie", "MetadataFetchers": [], "ImageFetchers": []}]},
    "Name": "Films", "CollectionType": "movies", "Paths": ["/films"], "RefreshLibrary": True}, ot)[0])
code, made = ask("POST", "/Users/New", {"Name": "ana", "Password": ana_pw}, ot)
ana_id = made["Id"]
if KIND == "emby":
    print("password", ask("POST", f"/Users/{ana_id}/Password", {"NewPw": ana_pw}, ot)[0])
ana, at = sign("ana", ana_pw, "Anas Phone")
items = []
for _ in range(60):
    _, got = ask("GET", f"/Users/{owner}/Items?Recursive=true&IncludeItemTypes=Movie&Fields=MediaSources", token=ot)
    items = (got or {}).get("Items", [])
    if len(items) >= 5 and all(i.get("RunTimeTicks") for i in items):
        break
    time.sleep(3)
print("films", [(i["Name"], (i.get("RunTimeTicks") or 0) // TICK) for i in items])
items.sort(key=lambda i: i["Name"])


def read(item, who=None):
    _, got = ask("GET", f"/Users/{who or ana}/Items/{item['Id']}", token=ot)
    data = (got or {}).get("UserData", {})
    return {k: data.get(k) for k in ("LastPlayedDate", "PlayCount", "PlaybackPositionTicks", "Played")}


def said(name, item):
    print(f"  {name:44} now={time.strftime('%H:%M:%S', time.gmtime())} {json.dumps(read(item))}")


def play(what, item, pos, session="s"):
    source = (item.get("MediaSources") or [{}])[0].get("Id", item["Id"])
    body = {"ItemId": item["Id"], "MediaSourceId": source, "PlaySessionId": session + item["Id"][:6],
            "PositionTicks": pos * TICK, "CanSeek": True, "IsPaused": False, "PlayMethod": "DirectPlay",
            "AudioStreamIndex": 1, "PlaybackRate": 1}
    path = {"start": "/Sessions/Playing", "progress": "/Sessions/Playing/Progress", "stop": "/Sessions/Playing/Stopped"}[what]
    return ask("POST", path, body, at, "Anas Phone")[0]


a, b, c, d, e = items[:5]
print("== a: broken off after 5 s of 1200")
said("before", a)
print(play("start", a, 0))
time.sleep(3)
said("just after the start", a)
print(play("progress", a, 5))
time.sleep(3)
said("after progress at 5 s", a)
print(play("stop", a, 5))
time.sleep(3)
said("after the stop at 5 s", a)
print("== b: broken off half way")
play("start", b, 0)
time.sleep(2)
play("progress", b, 600)
time.sleep(2)
said("half way", b)
play("stop", b, 600)
time.sleep(3)
said("after the stop half way", b)
print("== c: started, and the app gone without a word")
play("start", c, 0)
time.sleep(3)
said("after the start", c)
print("== d: watched whole")
play("start", d, 0)
time.sleep(2)
play("stop", d, 1195)
time.sleep(3)
said("after the stop at the end", d)
ask("DELETE", f"/Users/{ana}/PlayedItems/{d['Id']}", token=at)
time.sleep(2)
said("marked unplayed by the member", d)
print("== e: marked played, never watched")
ask("POST", f"/Users/{ana}/PlayedItems/{e['Id']}", token=at)
time.sleep(2)
said("marked played", e)
print("another account of film a:", json.dumps(read(a, owner)))
time.sleep(61)
play("start", b, 600, session="t")
time.sleep(3)
said("b resumed a minute later, not stopped", b)
print("== the server restarted while b and c play")
docker("restart", KIND)
up()
time.sleep(8)
for name, item in (("a", a), ("b", b), ("c", c), ("d", d)):
    said(f"{name} after the restart", item)
_, listed = ask("GET", f"/Users/{ana}/Items?Recursive=true&IncludeItemTypes=Movie&Fields=UserData", token=ot)
print("a listing carries it:", [(i["Name"], (i.get("UserData") or {}).get("LastPlayedDate")) for i in (listed or {}).get("Items", [])])
print("== what its log says")
log = docker("logs", KIND)
lines = (log.stdout + log.stderr).splitlines()
words = ("play", "ana", "owner", "ws ", "auth", "films", "probe", "phone", "127.0.0.1", "172.")
kept = [line for line in lines if any(word in line.lower() for word in words)]
for one in (ot, at, owner_pw, ana_pw):
    kept = [line.replace(one, "<withheld>") for line in kept]
print(f"{len(lines)} lines, {len(kept)} of them")
print("\n".join(line[:260] for line in kept[-90:]))
