#!/usr/bin/env python3
"""LC-QuAD 2.0 oracle executor (Fix ladder for E3, no LLM).

System under test: gold `sparql_wikidata` -> normalize -> execute against
a pinned Wikidata-neighborhood snapshot -> answer sets. This certifies the
SPARQL-exact path (normalization + engine semantics) on human complex
queries across all 13 LC-QuAD 2.0 template groups, reusing the E2 harness
shape (scripts/qald_baseline.py).

Upstream ships NO recorded answers, so there is no gold answer set to EM
against (see scripts/lcquad_fetch.py). Metrics, in priority order:
  1. GATE: oracle execution success rate = fraction of gold SPARQL that
     parses and executes without engine error (snapshot or parseonly).
  2. DIAGNOSTIC: live-WDQS non-empty rate + snapshot-vs-live agreement on
     samples (drift probe; 2019 gold vs current WDQS).

Gold SPARQL carries NO PREFIX declarations (bare `wd:`/`wdt:`/`p:`/
`ps:`/`pq:`/`rdfs:`), so normalization N0 prepends the standard block
before parse/execute AND before live execution (WDQS needs it too).

Normalization rules (recorded in report):
  N0 PREFIX inject: wd, wdt, p, ps, pq, rdfs, bd (gold declares none).
  N1 Truthy mapping: non-deprecated claims -> wdt:P triples (best-rank
     collapse, qualifiers dropped) -- same as E2 N2.
  N1b Statement reification (NEW vs E2): each kept claim also emits a
     statement node `<entity>-stmt-<pid>-<idx>` with `p:P`, `ps:P`,
     `pq:PQ` edges so qualifier queries (`p:/ps:/pq:`, the headline
     LC-QuAD 2.0 feature: 7,468 rows) execute locally.
  N2 Labels: rdfs:label @en per entity (FILTER lang / STRSTARTS support).
  N3 Answer projection mirrors E2 N4: first bound SELECT var per row;
     URIs as full IRIs; literals lexical, lang tags dropped. ASK ->
     "true"/"false". COUNT aggregates flow through as their value.
  N4 Bag/DISTINCT: engine evaluates DISTINCT; final comparison is set
     based (recorded deviation, same as E2 N5).

Snapshot cache: <out>/snapshot.nt (rebuilt when missing). Full-eval build
is hop-capped (22,792 distinct seed QIDs across 30,226 queries); caps are
recorded in the report -- multi-hop chains beyond the cap return empty
(no error), which the per-template empty-rate exposes honestly.

Engine: rdflib (pinned in report); representative shapes also execute
against the repo Oxigraph store (tests/tests/phase14_qald.rs covers
two-hop DISTINCT / COUNT / ASK / wdt:P279* transfer shapes).

Usage:
  python3 scripts/lcquad_baseline.py --gold data/evals/lcquad2_10/gold.jsonl --out data/evals/lcquad2_10
  python3 scripts/lcquad_baseline.py --gold ... --out ... --mode live --workers 4
  python3 scripts/lcquad_baseline.py --gold ... --out ... --mode parseonly   # full 30k, no network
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
QID_RE = re.compile(r"\bQ\d+\b")
WD = "http://www.wikidata.org/entity/"
WDT = "http://www.wikidata.org/prop/direct/"
WDP = "http://www.wikidata.org/prop/"
WDPS = "http://www.wikidata.org/prop/statement/"
WDPQ = "http://www.wikidata.org/prop/qualifier/"
WDS_BASE = "http://www.wikidata.org/entity/statement/"
WQS = "https://query.wikidata.org/sparql"

PREFIXES = (
    "PREFIX wd: <http://www.wikidata.org/entity/> "
    "PREFIX wdt: <http://www.wikidata.org/prop/direct/> "
    "PREFIX p: <http://www.wikidata.org/prop/> "
    "PREFIX ps: <http://www.wikidata.org/prop/statement/> "
    "PREFIX pq: <http://www.wikidata.org/prop/qualifier/> "
    "PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#> "
    "PREFIX bd: <http://www.bigdata.com/rdf#> "
)


def inject(sparql: str) -> str:
    """N0: prepend standard prefixes unless already declared."""
    if re.search(r"(?i)\bPREFIX\b", sparql or ""):
        return sparql
    return PREFIXES + (sparql or "")


def _api(params: dict, tries: int = 5):
    import urllib.error
    q = urllib.parse.urlencode(params)
    for attempt in range(tries):
        try:
            req = urllib.request.Request("https://www.wikidata.org/w/api.php?" + q, headers=UA)
            with urllib.request.urlopen(req, timeout=60) as r:
                return json.load(r)
        except urllib.error.HTTPError as e:
            if e.code == 429 and attempt < tries - 1:
                time.sleep(15 * (attempt + 1))
                continue
            raise
        except Exception:
            if attempt == tries - 1:
                raise
            time.sleep(2.0 * (attempt + 1))
    raise RuntimeError("unreachable")


def _fetch_chunk(chunk: list[str]) -> dict:
    d = _api({"action": "wbgetentities", "ids": "|".join(chunk),
              "format": "json", "languages": "en",
              "props": "labels|claims", "maxlag": "5"})
    return d.get("entities", {})


def fetch_entities(qids: list[str], tag: str = "fetch") -> dict:
    """Sequential-ish batched fetch with 429 backoff (E2-proven)."""
    import urllib.error
    chunks = [qids[i:i + 40] for i in range(0, len(qids), 40)]
    out: dict = {}
    for n, chunk in enumerate(chunks, 1):
        for attempt in range(6):
            try:
                out.update(_fetch_chunk(chunk))
                break
            except urllib.error.HTTPError as e:
                if e.code == 429 and attempt < 5:
                    time.sleep(10 * (attempt + 1))
                    continue
                raise
        if n % 10 == 0 or n == len(chunks):
            print(f"  {tag} batch {n}/{len(chunks)} ({len(out)} entities)", flush=True)
        time.sleep(0.5)
    return out


def snak_value_text(dv: dict):
    """Mainsnak datavalue -> (kind, text). kind in uri|literal."""
    t = dv.get("type")
    v = dv.get("value")
    if t == "wikibase-entityid" and isinstance(v, dict):
        return "uri", WD + v["id"]
    if t == "string":
        return "literal", str(v)
    if t == "time":
        return "literal", str(v.get("time", v)) if isinstance(v, dict) else str(v)
    if t == "quantity":
        if isinstance(v, dict):
            return "literal", str(v.get("amount", v))
        return "literal", str(v)
    if t == "monolingualtext":
        if isinstance(v, dict):
            return "literal", str(v.get("text", ""))
        return "literal", str(v)
    return None, None


def materialize(entities: dict, keep_pids: set[str] | None = None) -> tuple[set[str], dict[str, set[str]]]:
    """Entities -> (N-Triples lines, pid -> object-QIDs for round 2).

    N1 truthy wdt:P triples (best-rank collapse) + N1b statement-node
    reification (`p:`/`ps:`/`pq:`) with qualifier edges, so qualifier
    queries execute locally.
    """
    lines: set[str] = set()
    obj_qids: dict[str, set[str]] = {}

    def esc(s: str) -> str:
        return s.replace("\\", "\\\\").replace('"', '\\"').replace("\n", " ")

    for qid, ent in entities.items():
        if not qid.startswith("Q"):
            continue
        subj = f"<{WD}{qid}>"
        try:
            label = ent["labels"]["en"]["value"]
            lines.add(f'{subj} <http://www.w3.org/2000/01/rdf-schema#label> "{esc(label)}"@en .')
        except KeyError:
            pass
        for pid, claims in (ent.get("claims") or {}).items():
            if not re.fullmatch(r"P\d+", pid):
                continue
            live = [c for c in claims if c.get("rank") in ("preferred", "normal")]
            preferred = [c for c in live if c.get("rank") == "preferred"]
            if preferred:
                live = preferred
            for idx, c in enumerate(live):
                try:
                    dv = c["mainsnak"]["datavalue"]
                except (KeyError, TypeError):
                    continue
                kind, text = snak_value_text(dv)
                if text is None:
                    continue
                pred = f"<{WDT}{pid}>"
                stmt = f"<{WDS_BASE}{qid}-{pid}-{idx}>"
                if kind == "uri":
                    m = re.fullmatch(rf"{re.escape(WD)}(Q\d+)", text)
                    if m and (keep_pids is None or pid in keep_pids):
                        obj_qids.setdefault(pid, set()).add(m.group(1))
                    lines.add(f"{subj} {pred} <{text}> .")
                    # N1b reification
                    lines.add(f"{subj} <{WDP}{pid}> {stmt} .")
                    lines.add(f"{stmt} <{WDPS}{pid}> <{text}> .")
                else:
                    lines.add(f'{subj} {pred} "{esc(text)}" .')
                    lines.add(f"{subj} <{WDP}{pid}> {stmt} .")
                    lines.add(f'{stmt} <{WDPS}{pid}> "{esc(text)}" .')
                # N1b qualifier edges
                for qpid, qslist in (c.get("qualifiers") or {}).items():
                    if not re.fullmatch(r"P\d+", qpid):
                        continue
                    for qs in qslist:
                        try:
                            qdv = qs["datavalue"]
                        except (KeyError, TypeError):
                            continue
                        qkind, qtext = snak_value_text(qdv)
                        if qtext is None:
                            continue
                        qpred = f"<{WDPQ}{qpid}>"
                        if qkind == "uri":
                            lines.add(f"{stmt} {qpred} <{qtext}> .")
                        else:
                            lines.add(f'{stmt} {qpred} "{esc(qtext)}" .')
    return lines, obj_qids


def build_snapshot(gold: list[dict], snap_path: Path, hops: int = 1,
                   max_entities: int = 30000) -> Path:
    """Query-seeded Wikidata neighborhood (anti-circular).

    Seeds are ONLY entity QIDs in gold SPARQL text; no answers exist
    upstream to leak. Round 2+ follows objects of predicates the queries
    traverse. Caps recorded by caller in report.
    """
    if snap_path.exists():
        print(f"snapshot cached: {snap_path}")
        return snap_path
    seed: set[str] = set()
    for g in gold:
        seed.update(QID_RE.findall(g.get("sparql", "")))
    print(f"round1: {len(seed)} query entities (no answers exist upstream)", flush=True)
    want_pids: set[str] = set()
    for g in gold:
        want_pids.update("P" + n for n in re.findall(r"[Pp](\d+)", g.get("sparql", "")))
    seen: set[str] = set()
    lines: set[str] = set()
    frontier = sorted(seed)
    for hop in range(1, hops + 1):
        frontier = [q for q in frontier if q not in seen]
        if not frontier:
            break
        print(f"hop{hop}: {len(frontier)} entities", flush=True)
        ents = fetch_entities(frontier, tag=f"hop{hop}")
        seen.update(k for k in ents if k.startswith("Q"))
        new_lines, per_pid = materialize(ents, want_pids)
        lines |= new_lines
        nxt: set[str] = set()
        for qs in per_pid.values():
            nxt.update(qs - seen)
        frontier = sorted(nxt)[:max_entities]
        if not frontier:
            break
    snap_path.parent.mkdir(parents=True, exist_ok=True)
    with open(snap_path, "w", encoding="utf-8") as f:
        for ln in sorted(lines):
            f.write(ln + "\n")
    print(f"wrote {snap_path} ({len(lines)} triples)")
    return snap_path


def parseonly(gold: list[dict]) -> list[dict]:
    """Check every gold SPARQL parses (no network)."""
    from rdflib.plugins.sparql import prepareQuery
    import rdflib
    print(f"engine: rdflib {rdflib.__version__}", flush=True)
    preds: list[dict] = []
    for row in gold:
        try:
            prepareQuery(inject(row.get("sparql", "")))
            preds.append({"id": row["id"], "answers": []})
        except Exception as e:
            preds.append({"id": row["id"], "answers": [],
                          "error": f"{type(e).__name__}: {str(e)[:160]}"})
    return preds


def _live_one(args) -> dict:
    row, = args
    import urllib.error
    sparql = inject(row.get("sparql", ""))
    answers: list[str] = []
    err = None
    for attempt in range(3):
        try:
            body = urllib.parse.urlencode({"query": sparql, "format": "json"}).encode()
            req = urllib.request.Request(WQS, data=body, headers={
                **UA, "Content-Type": "application/x-www-form-urlencoded",
                "Accept": "application/sparql-results+json"})
            with urllib.request.urlopen(req, timeout=180) as r:
                blob = json.load(r)
            if "boolean" in blob:
                answers = [str(bool(blob["boolean"])).lower()]
            else:
                vars_order = blob.get("head", {}).get("vars", [])
                for b in blob.get("results", {}).get("bindings", []):
                    for var in vars_order:
                        cell = b.get(var)
                        if cell and cell.get("value") is not None:
                            answers.append(str(cell["value"]))
                            break
            err = None
            break
        except urllib.error.HTTPError as e:
            err = f"HTTP {e.code}"
            if e.code in (429, 500, 502, 503, 504) and attempt < 2:
                time.sleep(10 * (attempt + 1))
                continue
            break
        except Exception as e:
            err = f"{type(e).__name__}"
            if attempt < 2:
                time.sleep(5 * (attempt + 1))
                continue
            break
    out = {"id": row["id"], "answers": answers}
    if err:
        out["error"] = err
    return out


def execute_live(gold: list[dict], workers: int = 4) -> list[dict]:
    """Execute gold SPARQL against WDQS (drift probe; 2019 gold vs now)."""
    from concurrent.futures import ThreadPoolExecutor
    preds: list[dict] = []
    with ThreadPoolExecutor(max_workers=workers) as pool:
        for n, out in enumerate(pool.map(_live_one, [(r,) for r in gold]), 1):
            preds.append(out)
            if n % 50 == 0:
                print(f"  live {n}/{len(gold)}", flush=True)
    return preds


def execute(gold: list[dict], snap_path: Path) -> list[dict]:
    from rdflib import Dataset
    import rdflib
    print(f"engine: rdflib {rdflib.__version__}", flush=True)
    g = Dataset()
    g.parse(str(snap_path), format="nt")
    print(f"snapshot triples: {len(g)}", flush=True)
    preds: list[dict] = []
    for row in gold:
        sparql = inject(row.get("sparql", ""))
        answers: list[str] = []
        try:
            res = g.query(sparql)
        except Exception as e:
            preds.append({"id": row["id"], "answers": [],
                          "error": f"{type(e).__name__}: {str(e)[:160]}"})
            continue
        try:
            if res.type == "ASK":
                answers = [str(bool(res.askAnswer)).lower()]
            else:
                for b in res.bindings:
                    if not b:
                        continue
                    vals = [b[k] for k in res.vars if k in b]
                    if not vals or vals[0] is None:
                        continue
                    answers.append(str(vals[0]))
        except Exception as e:
            preds.append({"id": row["id"], "answers": [],
                          "error": f"ser:{type(e).__name__}"})
            continue
        preds.append({"id": row["id"], "answers": answers})
    return preds


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--gold", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--no-build", action="store_true")
    ap.add_argument("--mode", default="snapshot",
                    choices=["snapshot", "live", "parseonly"])
    ap.add_argument("--workers", type=int, default=4)
    ap.add_argument("--hops", type=int, default=3)
    ap.add_argument("--max-entities", type=int, default=5000)
    args = ap.parse_args()
    gold = [json.loads(l) for l in open(args.gold, encoding="utf-8") if l.strip()]
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    snap = out / "snapshot.nt"
    if args.mode == "live":
        preds = execute_live(gold, args.workers)
    elif args.mode == "parseonly":
        preds = parseonly(gold)
    else:
        if not args.no_build:
            build_snapshot(gold, snap, hops=args.hops,
                           max_entities=args.max_entities)
        preds = execute(gold, snap)
    with open(out / "pred.jsonl", "w", encoding="utf-8") as f:
        for p in preds:
            f.write(json.dumps({"id": p["id"], "answers": p["answers"]}) + "\n")
    errs = sum(1 for p in preds if "error" in p)
    print(f"wrote {out / 'pred.jsonl'} ({len(preds)} rows, {errs} engine errors)")
    for p in preds:
        if "error" in p:
            print(f"  {p['id']}: {p['error']}")
    # per-template breakdown (plan requires logging which types fail)
    by_tpl: dict[str, dict] = {}
    id2gold = {g["id"]: g for g in gold}
    id2pred = {p["id"]: p for p in preds}
    for gid, gld in id2gold.items():
        t = str(gld.get("template_id", "?"))
        d = by_tpl.setdefault(t, {"total": 0, "errors": 0, "nonempty": 0})
        d["total"] += 1
        pr = id2pred.get(gid, {})
        if "error" in pr:
            d["errors"] += 1
        if pr.get("answers"):
            d["nonempty"] += 1
    with open(out / "metrics.json", "w", encoding="utf-8") as f:
        json.dump({"mode": args.mode, "total": len(preds), "errors": errs,
                   "by_template": by_tpl}, f, indent=2)
    print(f"wrote {out / 'metrics.json'}")
    for t in sorted(by_tpl):
        d = by_tpl[t]
        print(f"  tpl={t:22s} n={d['total']:6d} err={d['errors']:5d} nonempty={d['nonempty']:6d}")


if __name__ == "__main__":
    main()
