#!/usr/bin/env python3
"""Build crates/alight-core/data/places.tsv.gz, the offline place names (reverse geocoding).

Only needed to refresh the data. Sources, unpacked into one folder (first argument):
  cities500.json    GeoNames cities500, as packaged by PyPI geonamescache (CC BY 4.0)
  admin1.geojson    Natural Earth ne_10m_admin_1_states_provinces (public domain)
  places.geojson    Natural Earth ne_10m_populated_places (public domain)
  territories.json  Unicode CLDR main/zh/territories.json (Unicode License)
  division/         JSON files of npm china-division (MIT)
Needs: shapely, scipy, opencc-python-reimplemented.

Output: tab separated, one line per place, already carrying its full hierarchy:
  lat lon country state city district latin-names
country/state/city are repeated only when they change from the line before ('' = same, '-' = none).
"""
import collections
import gzip
import json
import math
import re
import sys
from pathlib import Path

from opencc import OpenCC
from scipy.spatial import cKDTree
from shapely import STRtree, points
from shapely.geometry import shape

SRC = Path(sys.argv[1])
OUT = Path(__file__).resolve().parent.parent / "crates/alight-core/data/places.tsv.gz"
load = lambda n: json.loads((SRC / n).read_text(encoding="utf-8"))
HAN = re.compile(r"^[\u3400-\u9fff·\-]+$")
t2s = OpenCC("t2s")
# Japanese character forms that differ from simplified Chinese and are not traditional forms either.
JP = str.maketrans("渋沢広浜桜関徳竜滝塩県斎辺黒囲条栄楽竈恵鉄気豊円図壱", "涩泽广滨樱关德龙泷盐县斋边黑围条荣乐灶惠铁气丰圆图壹")
# Alternate names that are not the place itself.
JUNK = re.compile(r"(教堂|机场|车站|大学|古城遗址|城堡|监狱)$")


def simplify(name, cc):
    return t2s.convert(name.translate(JP) if cc == "JP" else name)


def xyz(lat, lon):
    la, lo = math.radians(lat), math.radians(lon)
    return math.cos(la) * math.cos(lo), math.cos(la) * math.sin(lo), math.sin(la)


def km(chord):
    return 2 * 6371 * math.asin(min(1, chord / 2))


rows = list(load("cities500.json").values())
print(len(rows), "places")

# ---- countries ----
terr = load("territories.json")["main"]["zh"]["localeDisplayNames"]["territories"]
country = lambda cc: terr.get(cc + "-alt-short") or terr.get(cc) or cc

# ---- Chinese names of big cities from Natural Earth ----
ne_zh = {}
for f in load("places.geojson")["features"]:
    p = {k.lower(): v for k, v in f["properties"].items()}
    gid = p.get("geonameid") or p.get("gn_id")
    if gid and int(gid) > 0 and p.get("name_zh"):
        ne_zh[int(gid)] = p["name_zh"]


def zh_names(r):
    """Usable Chinese names, best first."""
    cc = r["countrycode"]
    raw = [a for a in r["alternatenames"] if HAN.match(a) and not JUNK.search(a) and len(a) < 12]
    # A name that is already simplified was written for mainland readers: prefer it to a converted one.
    out = sorted(raw, key=lambda a: (simplify(a, cc) != a, len(a)))
    out = [simplify(a, cc) for a in out]
    if r["geonameid"] in ne_zh and HAN.match(ne_zh[r["geonameid"]]):
        out.insert(0, simplify(ne_zh[r["geonameid"]], cc))
    return list(dict.fromkeys(out))


for r in rows:
    r["zh"] = zh_names(r)
    r["label"] = r["zh"][0] if r["zh"] else r["name"]

# ---- state / province: polygon the place is in ----
geoms, props = [], []
for f in load("admin1.geojson")["features"]:
    if f["geometry"]:
        geoms.append(shape(f["geometry"]))
        props.append(f["properties"])
tree = STRtree(geoms)
pts = points([(r["longitude"], r["latitude"]) for r in rows])
hit = collections.defaultdict(list)
for i, g in zip(*tree.query(pts, predicate="within")):
    hit[i].append(g)
near_i, near_g = tree.query_nearest(pts, max_distance=0.3, all_matches=False)
nearest = dict(zip(near_i.tolist(), near_g.tolist()))
for i, r in enumerate(rows):
    r["state"] = ""
    for g in hit.get(i, []) + ([nearest[i]] if i in nearest else []):
        p = props[g]
        if p["iso_a2"] == r["countrycode"]:
            r["state"] = t2s.convert(p["name_zh"] or "") or p["name"] or ""
            break
for r in rows:
    if r["state"] in (country(r["countrycode"]), country(r["countrycode"]) + "市") or r["countrycode"] == "SG":
        r["state"] = ""

# ---- the city a place belongs to: large cities reach further ----
# Numbered parts ("Paris 16 Passy", "Lyon 03") are never a city of their own.
PART = re.compile(r"^\w+ \d\d?(er?)?\b")
big = [r for r in rows if r["population"] >= 30000 and not PART.match(r["name"])]
big_tree = cKDTree([xyz(r["latitude"], r["longitude"]) for r in big])
_, idx = big_tree.query([xyz(r["latitude"], r["longitude"]) for r in rows], k=24)
for r, ks in zip(rows, idx):
    here = xyz(r["latitude"], r["longitude"])
    best = None
    for k in ks:
        c = big[k]
        if c["countrycode"] != r["countrycode"] or c["state"] != r["state"]:
            continue
        d = km(math.dist(here, xyz(c["latitude"], c["longitude"])))
        reach = 0.018 * math.sqrt(c["population"])  # 10 M: 57 km, 1 M: 18 km, 100 k: 5.7 km
        if d > max(reach, 3):
            continue
        # Parts of a city are listed as places of their own; the city as a whole wins near them.
        score = (d + 1.5) / reach
        if best is None or score < best[0]:
            best = (score, c)
    c = best[1] if best else r
    r["city"] = c["label"]
    r["district"] = r["label"] if c is not r else ""

# ---- mainland China: official province / city / district from the division tables ----
prov = {p["code"]: p["name"] for p in load("division/provinces.json")}
cities = {c["code"]: c["name"] for c in load("division/cities.json")}
areas = load("division/areas.json")
area_name = {a["code"]: a["name"] for a in areas}
# "市辖区", "县" ...: placeholders of the four municipalities and of directly governed counties.
FAKE = re.compile(r"^(市辖区|县|.*直辖县级行政区划)$")
by_name = collections.defaultdict(set)
for a in areas:
    if a["name"] != "市辖区":
        by_name[prov[a["provinceCode"]], a["name"]].add((a["cityCode"], a["code"]))
for s in load("division/streets.json"):
    by_name[prov[s["provinceCode"]], s["name"]].add((s["cityCode"], s["areaCode"]))
city_only = {(prov[c["provinceCode"]], c["name"]): c["code"] for c in load("division/cities.json") if not FAKE.match(c["name"])}

cn = [r for r in rows if r["countrycode"] == "CN" and r["state"]]
known, open_ = [], []
for r in cn:
    cand = set()
    for n in r["zh"]:
        for form in (n, n + "街道", n + "镇", n + "乡", n + "区", n + "县", n + "市"):
            cand |= by_name.get((r["state"], form), set())
    r["cand"] = cand
    own_city = next((city_only[r["state"], n] for n in (x + s for x in r["zh"] for s in ("", "市")) if (r["state"], n) in city_only), None)
    if own_city and r["population"] >= 100000:
        r["area"] = (own_city, None)
        known.append(r)
    elif len({c for c in cand}) == 1:
        r["area"] = next(iter(cand))
        known.append(r)
    else:
        open_.append(r)
ktree = cKDTree([xyz(r["latitude"], r["longitude"]) for r in known])
for r in open_:
    ds, ks = ktree.query(xyz(r["latitude"], r["longitude"]), k=12)
    around = [(km(d), known[k]["area"]) for d, k in zip(ds, ks) if known[k]["state"] == r["state"]]
    pick = next((a for d, a in around if a in r["cand"]), None)
    if not pick:
        pick = next((a for d, a in around if d < 25), None)
    r["area"] = pick
drop = 0
for r in cn:
    a = r.get("area")
    if not a:
        continue
    city, area = a
    cname = cities.get(city, "")
    r["city"] = r["state"] if FAKE.match(cname) and r["state"].endswith("市") else ("" if FAKE.match(cname) else cname)
    r["district"] = area_name.get(area, "") if area else ""
    if r["district"] == "市辖区":
        r["district"] = ""
    if not r["city"]:
        r["city"], r["district"] = r["district"] or r["label"], ""
    drop += 1
print("mainland places with official hierarchy:", drop, "of", len(cn))

# ---- write ----
seen = set()
lines = []
for r in rows:
    key = (round(r["latitude"], 3), round(r["longitude"], 3))
    if key in seen:
        continue
    seen.add(key)
    c, s, y, d = country(r["countrycode"]), r["state"], r["city"], r["district"]
    if s == y or s == y + "市":
        s = ""
    if d == y:
        d = ""
    clean = lambda t: re.sub(r"[\t\n|/]", " ", t).strip()
    lines.append((clean(c), clean(s), clean(y), key[0], key[1], clean(d), clean(r["name"])))
lines.sort()
buf, prev = [], ("", "", "")
for c, s, y, la, lo, d, latin in lines:
    cur = (c, s or "-", y or "-")
    head = ["" if a == b else a for a, b in zip(cur, prev)]
    prev = cur
    buf.append("\t".join([f"{la:.3f}", f"{lo:.3f}", *head, d, latin if latin != d and latin != y else ""]))
data = "\n".join(buf).encode()
OUT.parent.mkdir(parents=True, exist_ok=True)
with open(OUT, "wb") as f, gzip.GzipFile(fileobj=f, mode="wb", compresslevel=9, mtime=0, filename="") as z:
    z.write(data)
print(len(lines), "lines", len(data), "bytes,", OUT.stat().st_size, "compressed")

ptree = cKDTree([xyz(l[3], l[4]) for l in lines])
for name, la, lo in [("西湖", 30.2467, 120.1485), ("萧山", 30.18, 120.27), ("外滩", 31.2397, 121.4900), ("陆家嘴", 31.2397, 121.5), ("故宫", 39.9163, 116.3972), ("昆山", 31.385, 120.98),
                     ("大理古城", 25.695, 100.16), ("丽江", 26.876, 100.23), ("清水寺", 34.9949, 135.785), ("涩谷", 35.659, 139.70), ("铁塔", 48.8584, 2.2945), ("伦敦", 51.5007, -0.1246),
                     ("旺角", 22.319, 114.169), ("台北101", 25.0338, 121.5645), ("NYC", 40.758, -73.9855), ("深圳湾", 22.52, 113.94), ("乌镇", 30.745, 120.49), ("拉萨", 29.655, 91.117),
                     ("因特拉肯", 46.686, 7.863), ("新加坡", 1.283, 103.86), ("曼谷", 13.75, 100.49), ("成都", 30.657, 104.065), ("色达", 32.27, 100.33), ("神农架", 31.74, 110.68), ("三亚", 18.22, 109.6), ("大阪", 34.6687, 135.5013)]:
    d, k = ptree.query(xyz(la, lo))
    print(name, f"{km(d):.1f}km", lines[k][:3], lines[k][5:])
