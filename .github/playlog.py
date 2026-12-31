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



docker("run", "-d", "--name", KIND, "-p", f"127.0.0.1:{PORT}:8096", "-e", "TZ=America/New_York",
       "-v", "/tmp/films:/films:ro", "-v", "/tmp/shows:/shows:ro", IMAGE)
print(KIND, up().get("Version"))
time.sleep(5)
owner_pw, ana_pw = secrets.token_urlsafe(12), secrets.token_urlsafe(12)
ask("POST", "/Startup/Configuration", {"UICulture": "en-US", "MetadataCountryCode": "US", "PreferredMetadataLanguage": "en"})
ask("GET", "/Startup/User")
ask("POST", "/Startup/User", {"Name": "owner", "Password": owner_pw})
ask("POST", "/Startup/RemoteAccess", {"EnableRemoteAccess": True, "EnableAutomaticPortMapping": False})
ask("POST", "/Startup/Complete")


def sign(name, pw, device):
    for one in (pw, ""):
        code, got = ask("POST", "/Users/AuthenticateByName", {"Username": name, "Pw": one}, device=device)
        if code == 200:
            return got["User"]["Id"], got["AccessToken"]
    sys.exit(f"{name} not signed in")


owner, ot = sign("owner", owner_pw, "Laptop")
for name, kind, where in (("Films", "movies", "/films"), ("Shows", "tvshows", "/shows")):
    print("library", ask("POST", f"/Library/VirtualFolders?name={name}&collectionType={kind}&refreshLibrary=true", {
        "LibraryOptions": {"PathInfos": [{"Path": where}], "TypeOptions": [
            {"Type": one, "MetadataFetchers": [], "ImageFetchers": []} for one in ("Movie", "Series", "Season", "Episode")]},
        "Name": name, "CollectionType": kind, "Paths": [where], "RefreshLibrary": True}, ot)[0])
ids = {}
for name in ("ana", "bo"):
    _, made = ask("POST", "/Users/New", {"Name": name, "Password": ana_pw}, ot)
    ids[name] = made["Id"]
    if KIND == "emby":
        ask("POST", f"/Users/{made['Id']}/Password", {"NewPw": ana_pw}, ot)
_, at = sign("ana", ana_pw, "Anas Phone")
_, bt = sign("bo", ana_pw, "Bos Tablet")
ana, bo = ids["ana"], ids["bo"]
for _ in range(60):
    _, got = ask("GET", "/Items?Recursive=true&IncludeItemTypes=Movie,Episode&Fields=MediaSources,ProviderIds", token=ot)
    items = (got or {}).get("Items", [])
    if len(items) >= 7 and all(i.get("RunTimeTicks") for i in items):
        break
    time.sleep(3)


def short(value):
    return json.dumps(value)[:1500]


print("== items")
_, got = ask("GET", "/Items?Recursive=true&IncludeItemTypes=Movie,Series,Episode&Fields=ProviderIds,ParentId", token=ot)
for i in got["Items"]:
    print(" ", {k: i.get(k) for k in ("Id", "Name", "Type", "ProviderIds", "SeriesId", "SeriesName", "ParentIndexNumber", "IndexNumber", "IndexNumberEnd", "RunTimeTicks")})
print("== asked by reference")
for query in ("AnyProviderIdEquals=tmdb.603", "AnyProviderIdEquals=Tmdb.603", "AnyProviderIdEquals=tvdb.79126", "HasTmdbId=true", "SearchTerm=Alpha%20Probe"):
    _, got = ask("GET", f"/Items?Recursive=true&IncludeItemTypes=Movie,Series&Fields=ProviderIds&{query}", token=ot)
    print(" ", query, [(i["Name"], i.get("ProviderIds")) for i in (got or {}).get("Items", [])])


def install():
    print("== playback reporting")
    print("  before:", [(p["Name"], p.get("Status"), p.get("Id")) for p in ask("GET", "/Plugins", token=ot)[1]])
    asked = {"CustomQueryString": "SELECT 1", "ReplaceUserId": False}
    print("  query without it:", ask("POST", "/user_usage_stats/submit_custom_query", asked, ot))
    _, known = ask("GET", "/Packages", token=ot)
    for one in known or []:
        if "playback report" in one.get("name", "").lower():
            print("  package", {k: v for k, v in one.items() if k in ("name", "guid", "id", "guids")}, [v.get("version") or v.get("versionStr") for v in one.get("versions", [])][:4])
            guid = one.get("guid")
            print("  install", ask("POST", f"/Packages/Installed/{urllib.request.quote(one['name'])}" + (f"?assemblyGuid={guid}" if guid else ""), token=ot))
            break
    else:
        print("  no package among", len(known or []))
    time.sleep(25)
    docker("restart", KIND)
    up()
    time.sleep(8)
    print("  after:", [(p["Name"], p.get("Status"), p.get("Id"), p.get("Version")) for p in ask("GET", "/Plugins", token=ot)[1]])
    print("  query with it:", ask("POST", "/user_usage_stats/submit_custom_query", asked, ot))


_, at = sign("ana", ana_pw, "Anas Phone")
_, bt = sign("bo", ana_pw, "Bos Tablet")


def play(what, item, pos, token, device, session="s", paused=False):
    source = (item.get("MediaSources") or [{}])[0].get("Id", item["Id"])
    body = {"ItemId": item["Id"], "MediaSourceId": source, "PlaySessionId": session + item["Id"][:6],
            "PositionTicks": pos * TICK, "CanSeek": True, "IsPaused": paused, "PlayMethod": "DirectPlay",
            "AudioStreamIndex": 1, "PlaybackRate": 1, "EventName": "Pause" if paused else "TimeUpdate"}
    path = {"start": "/Sessions/Playing", "progress": "/Sessions/Playing/Progress", "stop": "/Sessions/Playing/Stopped"}[what]
    return ask("POST", path, body, token, device)[0]


film = next(i for i in items if i["Type"] == "Movie" and "Alpha" in i["Name"])
other = next(i for i in items if i["Type"] == "Movie" and "Bravo" in i["Name"])
episode = next(i for i in items if i["Type"] == "Episode")
print("ids", {"ana": ana, "bo": bo}, "film", film["Id"], "episode", episode["Id"])



for one, token, device in ((film, at, "Anas Phone"), (episode, bt, "Bos Tablet")):
    play("start", one, 0, token, device)
source = film["MediaSources"][0]["Id"]
for path in (f"/Videos/{film['Id']}/stream.mp4?Static=true&MediaSourceId={source}", f"/Videos/{film['Id']}/stream.mkv?VideoCodec=h264&AudioCodec=aac&VideoBitrate=100000&AudioBitrate=32000&MaxWidth=64&MediaSourceId={source}&DeviceId=Anas%20Phone-1&PlaySessionId=s1"):
    try:
        req = urllib.request.Request(BASE + path, headers=auth(at, "Anas Phone"))
        with urllib.request.urlopen(req, timeout=60) as r:
            print("streamed", path.split("?")[0].rsplit("/", 1)[1], r.status, len(r.read(20000)))
    except Exception as e:
        print("not streamed", path.split("?")[0].rsplit("/", 1)[1], e)
for second in range(0, 40, 5):
    time.sleep(5)
    play("progress", film, second, at, "Anas Phone", paused=second == 20)
    play("progress", episode, second, bt, "Bos Tablet")
ask("POST", f"/Users/{ana}/PlayedItems/{other['Id']}", token=at)
play("stop", film, 40, at, "Anas Phone")
play("stop", episode, 1195, bt, "Bos Tablet")
ask("POST", "/Sessions/Logout", token=bt, device="Bos Tablet")
time.sleep(8)
got = docker("logs", KIND)
import re
lines = (got.stdout + got.stderr).splitlines()
inside = docker("exec", KIND, "sh", "-c", "cat /config/logs/embyserver.txt /config/log/*.log 2>/dev/null").stdout.splitlines()
for where, held in (("container log", lines), ("file log", inside)):
    print(f"== {where}: {len(held)} lines")
    for line in held[-400:] if where == "container log" else [l for l in held if re.search("play|Alpha|Bravo|Night|Day|ana\\b|transcod|ffmpeg", l, re.I)][-120:]:
        for hidden in (owner_pw, ana_pw, ot, at, bt):
            line = line.replace(hidden, "HIDDEN")
        print("  |", line[:400])
