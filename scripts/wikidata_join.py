#!/usr/bin/env python3
"""Wikidata per-film cast join for same-title remake partition (Fix #1-data).

For each ambiguous MetaQA title (one label, N release years), resolve each
`label#year` slice to Wikidata film items (P31=Q11424, P577 year match) and
record per-sense P161 cast / P57 director name sets. Output is a JSON cache:

  {title_norm: {year_str: {"qids": [...], "cast": [...], "directors": [...]}}}

No LLM. No gold answers read. Title matching is exact-label + year only —
nothing fitted to MetaQA answer sets.

Usage:
  python3 scripts/wikidata_join.py --build --cache data/evals/metaqa_full/wikidata_cache.json
  python3 scripts/wikidata_join.py --check "Planet of the Apes"
"""

from __future__ import annotations

import argparse
import json
import re
import time
import urllib.parse
import urllib.request
from pathlib import Path

UA = {"User-Agent": "ontology-eval/1.0 (research; no-LLM eval)"}
FILM_QID = "Q11424"
YEAR_RE = re.compile(r"(\d{4})")


def norm(s: str) -> str:
    return str(s).strip().lower()


def _api(params: dict, tries: int = 5):
    import urllib.error
    q = urllib.parse.urlencode(params)
    for attempt in range(tries):
        try:
            req = urllib.request.Request("https://www.wikidata.org/w/api.php?" + q, headers=UA)
            with urllib.request.urlopen(req, timeout=30) as r:
                return json.load(r)
        except urllib.error.HTTPError as e:
            if e.code == 429:
                wait = 15 * (attempt + 1)
                try:
                    ra = e.headers.get("Retry-After")
                    if ra:
                        wait = max(wait, int(ra))
                except (TypeError, ValueError):
                    pass
                time.sleep(wait)
                if attempt == tries - 1:
                    raise
                continue
            if attempt == tries - 1:
                raise
            time.sleep(2.0 * (attempt + 1))
        except Exception:
            if attempt == tries - 1:
                raise
            time.sleep(2.0 * (attempt + 1))
    raise RuntimeError("unreachable")


def search_titles(title: str, limit: int = 15) -> list[dict]:
    d = _api({"action": "wbsearchentities", "search": title, "language": "en",
              "format": "json", "limit": limit})
    return d.get("search", [])


def fetch_entities(qids: list[str]) -> dict:
    out: dict = {}
    for i in range(0, len(qids), 40):
        chunk = qids[i:i + 40]
        d = _api({"action": "wbgetentities", "ids": "|".join(chunk), "format": "json",
                  "languages": "en", "props": "labels|claims"})
        out.update(d.get("entities", {}))
        time.sleep(0.2)
    return out


def film_years_of(claims: dict) -> list[int]:
    yrs = set()
    for c in claims.get("P577", []):
        try:
            t = c["mainsnak"]["datavalue"]["value"]["time"]
            m = YEAR_RE.search(t)
            if m:
                yrs.add(int(m.group(1)))
        except (KeyError, TypeError):
            continue
    return sorted(yrs)


def is_film(claims: dict) -> bool:
    for c in claims.get("P31", []):
        try:
            if c["mainsnak"]["datavalue"]["value"]["id"] == FILM_QID:
                return True
        except (KeyError, TypeError):
            continue
    return False


def qid_names(qids: list[str]) -> dict[str, str]:
    """QID -> English label (batched)."""
    labels: dict[str, str] = {}
    ents = fetch_entities(sorted(set(qids)))
    for qid, ent in ents.items():
        try:
            labels[qid] = ent["labels"]["en"]["value"]
        except KeyError:
            continue
    return labels


def resolve_title(title: str, want_years: list[int],
                  name_cache: dict[str, str]) -> dict[str, dict]:
    """Return {year_str: {qids, cast, directors}} for wanted sense years."""
    cands = search_titles(title)
    if not cands:
        return {}
    qids = [c["id"] for c in cands if c.get("id", "").startswith("Q")]
    ents = fetch_entities(qids)
    # name cache for cast/director QIDs (shared across titles)
    result: dict[str, dict] = {str(y): {"qids": [], "cast": [], "directors": [], "writers": []} for y in want_years}
    need_names: set[str] = set()
    per_qid: dict[str, tuple[list[str], list[str], list[str], list[int]]] = {}
    for qid, ent in ents.items():
        claims = ent.get("claims", {})
        if not is_film(claims):
            continue
        for y in film_years_of(claims):
            if y not in want_years:
                continue
            cast, dirs = [], []
            for c in claims.get("P161", []):
                try:
                    cast.append(c["mainsnak"]["datavalue"]["value"]["id"])
                except (KeyError, TypeError):
                    continue
            for c in claims.get("P57", []):
                try:
                    dirs.append(c["mainsnak"]["datavalue"]["value"]["id"])
                except (KeyError, TypeError):
                    continue
            writs = []
            for c in claims.get("P58", []):
                try:
                    writs.append(c["mainsnak"]["datavalue"]["value"]["id"])
                except (KeyError, TypeError):
                    continue
            per_qid[qid] = (cast, dirs, writs, [y])
            need_names.update(cast)
            need_names.update(dirs)
            need_names.update(writs)
    missing = [q for q in need_names if q not in name_cache]
    if missing:
        name_cache.update(qid_names(missing))
    for qid, (cast, dirs, writs, ys) in per_qid.items():
        for y in ys:
            slot = result[str(y)]
            slot["qids"].append(qid)
            slot["cast"].extend(name_cache[q] for q in cast if q in name_cache)
            slot["directors"].extend(name_cache[q] for q in dirs if q in name_cache)
            slot["writers"].extend(name_cache[q] for q in writs if q in name_cache)
    for slot in result.values():
        slot["cast"] = sorted(set(slot["cast"]))
        slot["directors"] = sorted(set(slot["directors"]))
        slot["writers"] = sorted(set(slot["writers"]))
    return result


def sparql(query: str, tries: int = 4):
    import urllib.error
    data = urllib.parse.urlencode({"query": query, "format": "json"}).encode()
    for attempt in range(tries):
        try:
            req = urllib.request.Request("https://query.wikidata.org/sparql", data=data,
                                         headers={**UA, "Content-Type": "application/x-www-form-urlencoded",
                                                  "Accept": "application/sparql-results+json"})
            with urllib.request.urlopen(req, timeout=120) as r:
                return json.load(r)["results"]["bindings"]
        except urllib.error.HTTPError as e:
            if e.code == 429 and attempt < tries - 1:
                time.sleep(20 * (attempt + 1))
                continue
            raise
        except Exception:
            if attempt == tries - 1:
                raise
            time.sleep(5 * (attempt + 1))
    raise RuntimeError("unreachable")


def resolve_batch_sparql(display: dict[str, str]) -> dict[str, list[tuple[str, int]]]:
    "docstring: norm label to film-qid/year list via batched SPARQL."
    # Exact rdfs:label match (label index, fast). display maps norm -> KB case.
    found: dict[str, list[tuple[str, int]]] = {}
    labels = sorted(display)
    for i in range(0, len(labels), 40):
        chunk = labels[i:i + 40]
        vals = " ".join('"' + display[l].replace('"', '').replace(chr(92), '') + '"@en' for l in chunk)
        q = ("SELECT ?film ?lab ?yr WHERE { VALUES ?lab { " + vals + " } "
             "?film rdfs:label ?lab. "
             "?film wdt:P31 wd:Q11424. ?film wdt:P577 ?date. "
             "BIND(YEAR(?date) AS ?yr). }")
        try:
            rows = sparql(q)
        except Exception as e:
            print(f"  sparql resolve batch {i // 40 + 1}: FAILED {e}")
            continue
        for r in rows:
            try:
                qid = r["film"]["value"].rsplit("/", 1)[-1]
                lab = norm(r["lab"]["value"])
                yr = int(r["yr"]["value"])
                found.setdefault(lab, []).append((qid, yr))
            except (KeyError, ValueError):
                continue
        time.sleep(1.0)
    return found


def fetch_credit_qids_sparql(qids: list[str]) -> dict[str, dict]:
    "docstring: film qid to role to person-qid lists, no labels (cheap)."
    out: dict[str, dict] = {}
    for i in range(0, len(qids), 60):
        chunk = qids[i:i + 60]
        vals = " ".join("wd:" + q for q in chunk)
        q = ("SELECT ?film ?role ?p WHERE { VALUES ?film { " + vals + " } "
             "{ ?film wdt:P161 ?p. BIND('cast' AS ?role) } UNION "
             "{ ?film wdt:P57 ?p. BIND('director' AS ?role) } UNION "
             "{ ?film wdt:P58 ?p. BIND('writer' AS ?role) } }")
        try:
            rows = sparql(q)
        except Exception as e:
            print(f"  sparql credit-qids batch {i // 60 + 1}: FAILED {e}")
            continue
        for r in rows:
            try:
                qid = r["film"]["value"].rsplit("/", 1)[-1]
                pq = r["p"]["value"].rsplit("/", 1)[-1]
                slot = out.setdefault(qid, {"cast": set(), "directors": set(), "writers": set()})
                slot[{"cast": "cast", "director": "directors", "writer": "writers"}[r["role"]["value"]]].add(pq)
            except KeyError:
                continue
        time.sleep(1.0)
    return out


TV_FILM_QIDS = {"Q11424", "Q506240", "Q106237", "Q24869"}  # film, TV film, TV movie, telefilm


def backfill_missing(cache_path: Path, subj_index: dict | None = None, max_titles: int = 0) -> dict:
    "docstring: resolve empty year-slots via wbsearchentities fallback."
    import sys as _sys
    _sys.path.insert(0, str(Path(__file__).parent))
    blob = json.loads(cache_path.read_text())
    cache = blob.get("titles", {})
    names = blob.get("names", {})
    if subj_index is None:
        from metaqa_baseline import load_kb
        subj_index, _ = load_kb()
    from sense_partition import film_sense_years
    # display case per label
    display: dict[str, str] = {}
    try:
        from huggingface_hub import hf_hub_download
        _kb = hf_hub_download("camazlucas/MetaQA", filename="kb/kb.txt", repo_type="dataset")
        with open(_kb, encoding="utf-8") as _f:
            for _line in _f:
                _p = _line.rstrip("\n").split("|")
                if len(_p) != 3:
                    continue
                _nl = norm(_p[0])
                if _nl in cache and _nl not in display:
                    display[_nl] = _p[0].strip()
    except Exception:
        pass
    todo = [(l, y) for l, e in cache.items() for y, s in e.items() if not s.get("qids")]
    print(f"missing slots: {len(todo)}", flush=True)
    if max_titles:
        todo = todo[:max_titles]
    new_qids: set[str] = set()
    for i, (label, year) in enumerate(todo):
        try:
            cands = search_titles(display.get(label, label), 12)
        except Exception as e:
            print(f"  [{i + 1}/{len(todo)}] {label}#{year}: search FAILED {e}")
            continue
        qids = [c["id"] for c in cands if c.get("id", "").startswith("Q")]
        if not qids:
            continue
        try:
            ents = fetch_entities(qids)
        except Exception:
            continue
        for qid, ent in ents.items():
            claims = ent.get("claims", {})
            inst = set()
            for c in claims.get("P31", []):
                try:
                    inst.add(c["mainsnak"]["datavalue"]["value"]["id"])
                except (KeyError, TypeError):
                    continue
            if not (inst & TV_FILM_QIDS):
                continue
            if int(year) not in film_years_of(claims):
                continue
            slot = cache[label][str(year)]
            if qid not in slot["qids"]:
                slot["qids"].append(qid)
                new_qids.add(qid)
        time.sleep(1.0)
        if (i + 1) % 25 == 0:
            print(f"  [{i + 1}/{len(todo)}] new qids so far: {len(new_qids)}", flush=True)
    print(f"resolved {len(new_qids)} new film qids; fetching credits...", flush=True)
    credit_qids = fetch_credit_qids_sparql(sorted(new_qids))
    need = sorted({p for cr in credit_qids.values() for k in ("cast", "directors", "writers") for p in cr.get(k, [])} - set(names))
    if need:
        print(f"resolving {len(need)} person labels...", flush=True)
        names.update(qid_names(need))
    for label, year in todo:
        slot = cache[label][str(year)]
        for q in slot.get("qids", []):
            cr = credit_qids.get(q, {})
            cur_c = set(slot.get("cast", []))
            cur_c.update(names[p] for p in cr.get("cast", set()) if p in names)
            slot["cast"] = sorted(cur_c)
            cur_d = set(slot.get("directors", []))
            cur_d.update(names[p] for p in cr.get("directors", set()) if p in names)
            slot["directors"] = sorted(cur_d)
            cur_w = set(slot.get("writers", []))
            cur_w.update(names[p] for p in cr.get("writers", set()) if p in names)
            slot["writers"] = sorted(cur_w)
    cache_path.write_text(json.dumps({"titles": cache, "names": names}))
    full = sum(1 for e in cache.values() if sum(1 for s in e.values() if s.get("qids") and s.get("cast")) >= 2)
    print(f"missing-fill done: {full}/{len(cache)} titles have both-sense cast")
    return cache


def backfill_credits(cache_path: Path, lo: int | None = None, hi: int | None = None) -> dict:
    "docstring: fill empty cast/directors/writers via qids + wbgetentities."
    blob = json.loads(cache_path.read_text())
    cache = blob.get("titles", {})
    names = blob.get("names", {})
    film_qids = sorted({q for e in cache.values() for s in e.values() for q in s.get("qids", [])})
    if lo is not None or hi is not None:
        film_qids = film_qids[lo or 0:hi]
        print(f"backfill slice [{lo or 0}:{hi}]: {len(film_qids)} film qids", flush=True)
    else:
        print(f"backfill: {len(film_qids)} film qids", flush=True)
    credit_qids = fetch_credit_qids_sparql(film_qids)
    need = sorted({p for cr in credit_qids.values() for k in ("cast", "directors", "writers") for p in cr.get(k, [])} - set(names))
    print(f"resolving {len(need)} person labels...", flush=True)
    if need:
        names.update(qid_names(need))
    for e in cache.values():
        for s in e.values():
            for q in s.get("qids", []):
                cr = credit_qids.get(q, {})
                if not s.get("cast"):
                    s["cast"] = sorted({names[p] for p in cr.get("cast", set()) if p in names})
                if not s.get("directors"):
                    s["directors"] = sorted({names[p] for p in cr.get("directors", set()) if p in names})
                if not s.get("writers"):
                    s["writers"] = sorted({names[p] for p in cr.get("writers", set()) if p in names})
    cache_path.write_text(json.dumps({"titles": cache, "names": names}))
    full = sum(1 for e in cache.values() if sum(1 for s in e.values() if s.get("qids") and s.get("cast")) >= 2)
    print(f"backfill done: {full}/{len(cache)} titles have both-sense cast")
    return cache


def fetch_credits_sparql(qids: list[str]) -> dict[str, dict]:
    "docstring: qid to cast/directors/writers English labels, batched."
    out: dict[str, dict] = {}
    for i in range(0, len(qids), 120):
        chunk = qids[i:i + 120]
        vals = " ".join("wd:" + q for q in chunk)
        q = ("SELECT ?film ?role ?name WHERE { VALUES ?film { " + vals + " } "
             "{ ?film wdt:P161 ?p. BIND('cast' AS ?role) } UNION "
             "{ ?film wdt:P57 ?p. BIND('director' AS ?role) } UNION "
             "{ ?film wdt:P58 ?p. BIND('writer' AS ?role) } "
             "?p rdfs:label ?name. FILTER(LANG(?name) = 'en'). }")
        try:
            rows = sparql(q)
        except Exception as e:
            print(f"  sparql credits batch {i // 120 + 1}: FAILED {e}")
            continue
        for r in rows:
            try:
                qid = r["film"]["value"].rsplit("/", 1)[-1]
                slot = out.setdefault(qid, {"cast": set(), "directors": set(), "writers": set()})
                slot[{"cast": "cast", "director": "directors", "writer": "writers"}[r["role"]["value"]]].add(r["name"]["value"])
            except KeyError:
                continue
        time.sleep(1.0)
    return {k: {rk: sorted(rv) for rk, rv in v.items()} for k, v in out.items()}


def build_cache(subj_index: dict, cache_path: Path) -> dict:
    """Build cache for every multi-year title in the KB index."""
    from sense_partition import film_sense_years  # reuse year extraction
    import sys
    sys.path.insert(0, str(Path(__file__).parent))

    cache: dict = {}
    if cache_path.exists():
        try:
            blob = json.loads(cache_path.read_text())
            cache = blob.get("titles", {})
        except Exception:
            pass
    # multi-year titles needing resolution (SPARQL batch path)
    want: dict[str, list[int]] = {}
    for label in subj_index:
        yrs = film_sense_years(subj_index, label)
        if len(yrs) >= 2 and yrs[-1] - yrs[0] >= 10 and str(label) not in cache:
            want[str(label)] = yrs
    print(f"resolving {len(want)} multi-year titles via SPARQL (cached: {len(cache)})", flush=True)
    if not want:
        return cache
    if _CHUNK[0] is not None:
        _lo, _hi = _CHUNK
        _keys = sorted(want)[_lo:_hi]
        print(f"chunk [{_lo}:{_hi}]: {len(_keys)} titles", flush=True)
        want = {k: want[k] for k in _keys}
    # Original-case labels for exact rdfs:label match (index-backed, fast).
    display: dict[str, str] = {}
    try:
        from metaqa_baseline import load_kb as _lk  # noqa: ensure cached kb path
        from huggingface_hub import hf_hub_download
        _kb = hf_hub_download("camazlucas/MetaQA", filename="kb/kb.txt", repo_type="dataset")
        with open(_kb, encoding="utf-8") as _f:
            for _line in _f:
                _p = _line.rstrip("\n").split("|")
                if len(_p) != 3:
                    continue
                _nl, _raw = norm(_p[0]), _p[0].strip()
                if _nl in want and _nl not in display:
                    display[_nl] = _raw
    except Exception:
        pass
    for _l in want:
        display.setdefault(_l, _l)
    found = resolve_batch_sparql(display)
    # match (label, year) -> film qids for wanted sense years
    film_years: dict[str, dict[str, list[str]]] = {}  # label -> year -> [qids]
    for label, yrs in want.items():
        slot: dict[str, list[str]] = {str(y): [] for y in yrs}
        for qid, yr in found.get(label, []):
            if yr in yrs and qid not in slot[str(yr)]:
                slot[str(yr)].append(qid)
        film_years[label] = slot
    all_qids = sorted({q for slot in film_years.values() for qs in slot.values() for q in qs})
    print(f"matched films: {len(all_qids)} qids; fetching credits...", flush=True)
    credits: dict[str, dict] = {}
    for _i in range(0, len(all_qids), 30):
        credits.update(fetch_credits_sparql(all_qids[_i:_i + 30]))
        print(f"  credits {min(_i + 30, len(all_qids))}/{len(all_qids)}", flush=True)
    for label, yrs in want.items():
        entry: dict[str, dict] = {}
        for y in yrs:
            qids = film_years[label][str(y)]
            cast, dirs, writs = set(), set(), set()
            for q in qids:
                cr = credits.get(q, {})
                cast.update(cr.get("cast", []))
                dirs.update(cr.get("directors", []))
                writs.update(cr.get("writers", []))
            entry[str(y)] = {"qids": qids, "cast": sorted(cast),
                             "directors": sorted(dirs), "writers": sorted(writs)}
        cache[label] = entry
    cache_path.write_text(json.dumps({"titles": cache, "names": {}}))
    hit = sum(1 for e in cache.values() if any(s["qids"] for s in e.values()))
    print(f"done: {len(cache)} titles cached, {hit} with >=1 film qid")
    return cache


_CHUNK: tuple[int | None, int | None] = (None, None)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--build", action="store_true")
    ap.add_argument("--check", default=None)
    ap.add_argument("--cache", default="data/evals/metaqa_full/wikidata_cache.json")
    ap.add_argument("--chunk", default=None, help="lo:hi slice of sorted todo labels")
    ap.add_argument("--backfill", action="store_true", help="fill empty credits via qids")
    ap.add_argument("--bfchunk", default=None, help="lo:hi slice over sorted film qids")
    ap.add_argument("--fill-missing", action="store_true", help="resolve empty year-slots via search fallback")
    args = ap.parse_args()
    if args.fill_missing:
        backfill_missing(Path(args.cache))
        return
    if args.backfill:
        _blo, _bhi = (None, None)
        if args.bfchunk:
            _a, _b = args.bfchunk.split(":")
            _blo, _bhi = (int(_a) if _a else None, int(_b) if _b else None)
        backfill_credits(Path(args.cache), _blo, _bhi)
        return
    if args.chunk:
        lo, hi = args.chunk.split(":")
        global _CHUNK
        _CHUNK = (int(lo) if lo else None, int(hi) if hi else None)
    if args.check:
        nc: dict[str, str] = {}
        print(json.dumps(resolve_title(args.check, [1968, 2001], nc), indent=1)[:2000])
        return
    if args.build:
        import sys
        sys.path.insert(0, str(Path(__file__).parent))
        from metaqa_baseline import load_kb
        subj, _ = load_kb()
        build_cache(subj, Path(args.cache))
        print(f"wrote {args.cache}")


if __name__ == "__main__":
    main()
