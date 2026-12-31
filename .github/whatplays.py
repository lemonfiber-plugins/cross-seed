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


install()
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


def query(sql):
    return short(ask("POST", "/user_usage_stats/submit_custom_query", {"CustomQueryString": sql, "ReplaceUserId": False}, ot))


for one, token, device in ((film, at, "Anas Phone"), (episode, bt, "Bos Tablet")):
    play("start", one, 0, token, device)
for second in range(0, 75, 5):
    time.sleep(5)
    play("progress", film, second, at, "Anas Phone")
    play("progress", episode, second, bt, "Bos Tablet")
print("== while it plays, after 75 s:", query("SELECT DateCreated, UserId, ItemId, PlayDuration FROM PlaybackActivity"))
play("stop", film, 75, at, "Anas Phone")
play("stop", episode, 75, bt, "Bos Tablet")
time.sleep(10)
print("== what playback reporting holds; the machine says", int(time.time()), time.strftime("%Y-%m-%d %H:%M:%S", time.gmtime()), "in UTC")
print("  all:", query("SELECT * FROM PlaybackActivity"))
print("  as an instant:", query("SELECT DateCreated, CAST(strftime('%s', DateCreated) AS INTEGER), CAST(strftime('%s', DateCreated, 'utc') AS INTEGER), CAST(strftime('%s', 'now') AS INTEGER), datetime('now', 'localtime') FROM PlaybackActivity"))
now = int(time.time())
for since in (now - 600, now + 600):
    print("  since", since - now, query(f"SELECT CAST(strftime('%s', DateCreated, 'utc') AS INTEGER) AS Started, UserId, ItemId, ItemType, ItemName, PlayDuration FROM PlaybackActivity WHERE Started >= {since} ORDER BY Started, rowid LIMIT 5"))
print("== accounts that may not see it")
_, me = ask("GET", f"/Users/{bo}", token=ot)
whole = me["Policy"]


def dates(who, item, parent):
    out = {}
    for name, path in (
        ("ids", f"/Users/{who}/Items?Ids={item['Id']}&Fields=UserDataLastPlayedDate"),
        ("ids recursive", f"/Users/{who}/Items?Ids={item['Id']}&Recursive=true&Fields=UserDataLastPlayedDate"),
        ("ids by query", f"/Items?UserId={who}&Ids={item['Id']}&Fields=UserDataLastPlayedDate"),
        ("parent", f"/Users/{who}/Items?ParentId={parent}&Recursive=true&Fields=UserDataLastPlayedDate"),
        ("item", f"/Users/{who}/Items/{item['Id']}"),
        ("user data", f"/UserItems/{item['Id']}/UserData?userId={who}"),
    ):
        code, got = ask("GET", path, token=ot, quiet=True)
        if isinstance(got, dict) and "Items" in got:
            got = [((i.get("UserData") or {}).get("LastPlayedDate")) for i in got["Items"] if i["Id"] == item["Id"]]
        elif isinstance(got, dict):
            got = [((got.get("UserData") or got).get("LastPlayedDate"))]
        out[name] = (code, got)
    return out


play("start", film, 0, bt, "Bos Tablet")
play("stop", film, 5, bt, "Bos Tablet")
time.sleep(3)
_, one = ask("GET", f"/Items?Ids={film['Id']}&Fields=ParentId,Path", token=ot)
parent = one["Items"][0].get("ParentId")
print("  free, the film:", dates(bo, film, parent))
print("  free, the episode:", dates(bo, episode, episode.get("SeriesId")))
print("  kept from every library:", ask("POST", f"/Users/{bo}/Policy", whole | {"EnableAllFolders": False, "EnabledFolders": []}, ot)[0])
print("   the film:", dates(bo, film, parent))
print("   the episode:", dates(bo, episode, episode.get("SeriesId")))
print("  rated:", ask("POST", f"/Users/{bo}/Policy", whole | {"MaxParentalRating": 1, "BlockUnratedItems": ["Movie", "Series", "Other"]}, ot)[0])
print("   the film:", dates(bo, film, parent))
print("   the episode:", dates(bo, episode, episode.get("SeriesId")))
print("== the plugin switched off or removed")
for p in ask("GET", "/Plugins", token=ot)[1]:
    if p["Name"] == "Playback Reporting":
        print("  ", p)
        print("  disabled:", ask("POST", f"/Plugins/{p['Id']}/{p.get('Version')}/Disable", token=ot)[0])
docker("restart", KIND)
up()
time.sleep(8)
print("  listed:", [(p["Name"], p.get("Status")) for p in ask("GET", "/Plugins", token=ot)[1] if "Playback" in p["Name"]])
print("  query:", ask("POST", "/user_usage_stats/submit_custom_query", {"CustomQueryString": "SELECT 1", "ReplaceUserId": False}, ot))
