#!/usr/bin/env python3
"""QALD-9-plus oracle executor (Fix ladder for E2, no LLM).

System under test: gold SPARQL -> normalize -> execute against a pinned
Wikidata-neighborhood snapshot -> answer sets. This certifies the
SPARQL-exact path (normalization + engine semantics: DISTINCT / OPTIONAL /
FILTER / COUNT / UNION / property paths / ASK) on human queries.
The snapshot is live Wikidata truthy-statement neighborhoods of entities
referenced by the gold SPARQL/answers (2-round closure) - never the gold
answer sets themselves.

Snapshot cache: <out>/snapshot.nt (rebuilt when missing).
Engine: rdflib <version> (pinned in report); representative QALD shapes
also execute against the repo Oxigraph store (tests/tests/phase14_qald.rs).

Normalization rules (recorded in report):
  N1 PREFIX wdt/wd honored; unknown PREFIX (dbo:/dbr:) left for engine.
  N2 Truthy mapping: non-deprecated claims -> wdt:P triples (best-rank
     collapsed; qualifiers dropped - single BEST_RANK per plan composer4 9).
  N3 Labels: rdfs:label @en added per entity (FILTER lang support).
  N4 Answer projection mirrors gold flattening: first bound SELECT var per
     row; URIs as full IRIs; literals as lexical form, lang tags dropped.
  N5 Bag/DISTINCT: engine evaluates DISTINCT; final scoring is set-EM
     (bag duplicates collapse - recorded deviation, affects only dup rows).

Usage:
  python3 scripts/qald_baseline.py --gold data/evals/qald9plus10/gold.jsonl --out data/evals/qald9plus10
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
PID_RE = re.compile(r"\bP\d+\b")
WD = "http://www.wikidata.org/entity/"
WDT = "http://www.wikidata.org/prop/direct/"
WQS = "https://query.wikidata.org/sparql"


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


def fetch_entities(qids: list[str], tag: str = "fetch", workers: int = 2) -> dict:
    """Sequential-ish batched fetch with 429 backoff (serialize on failure)."""
    import urllib.error
    chunks = [qids[i:i + 40] for i in range(0, len(qids), 40)]
    out: dict = {}
    failures = 0
    for n, chunk in enumerate(chunks, 1):
        for attempt in range(6):
            try:
                out.update(_fetch_chunk(chunk))
                failures = 0
                break
            except urllib.error.HTTPError as e:
                if e.code == 429 and attempt < 5:
                    time.sleep(10 * (attempt + 1))
                    continue
                raise
        if n % 10 == 0 or n == len(chunks):
            print(f"  {tag} batch {n}/{len(chunks)} ({len(out)} entities)", flush=True)
        time.sleep(0.5 if not failures else 2.0)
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
    """Entities -> (N-Triples lines, pid -> object-QIDs for round 2)."""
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
            # N2 best-rank collapse: preferred wins over normal; deprecated dropped.
            live = [c for c in claims if c.get("rank") in ("preferred", "normal")]
            preferred = [c for c in live if c.get("rank") == "preferred"]
            if preferred:
                live = preferred
            for c in live:
                try:
                    dv = c["mainsnak"]["datavalue"]
                except (KeyError, TypeError):
                    continue
                kind, text = snak_value_text(dv)
                if text is None:
                    continue
                pred = f"<{WDT}{pid}>"
                if kind == "uri":
                    m = re.fullmatch(rf"{re.escape(WD)}(Q\d+)", text)
                    if m and (keep_pids is None or pid in keep_pids):
                        obj_qids.setdefault(pid, set()).add(m.group(1))
                    lines.add(f"{subj} {pred} <{text}> .")
                else:
                    lines.add(f'{subj} {pred} "{esc(text)}" .')
    return lines, obj_qids


def build_snapshot(gold: list[dict], snap_path: Path, max_entities: int = 5000) -> Path:
    """Query-seeded Wikidata neighborhood (anti-circular).

    Seeds are ONLY the entity QIDs that appear in gold SPARQL text; gold
    answer sets are never used to seed. Round 2 follows objects of
    predicates that the queries traverse (i.e. exactly the edges an
    executor would walk). Full-extension queries (`?uri wdt:P31 wd:X`,
    `?uri wdt:P495 wd:X`) therefore CANNOT be satisfied by a local
    neighborhood - that is a real limitation of subgraph execution and is
    reported as such, not papered over.
    """
    if snap_path.exists():
        print(f"snapshot cached: {snap_path}")
        return snap_path
    seed: set[str] = set()
    for g in gold:
        seed.update(QID_RE.findall(g.get("sparql", "")))
    print(f"round1: {len(seed)} query entities (answers NOT used as seeds)", flush=True)
    # Only follow predicates the gold queries actually traverse (bounds closure).
    want_pids: set[str] = set()
    for g in gold:
        want_pids.update("P" + n for n in re.findall(r"[Pp](\d+)", g.get("sparql", "")))
    seen: set[str] = set()
    lines: set[str] = set()
    frontier = sorted(seed)
    for hop in range(1, 4):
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


def _live_one(args) -> dict:
    "docstring: execute one gold SPARQL against WDQS (worker)."
    row, = args
    import urllib.error
    sparql = row.get("sparql", "")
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
    """Execute gold SPARQL against the public Wikidata Query Service.

    The recorded gold answers were produced on Wikidata ~2021; WDQS serves
    current truthy data, so EM here measures endpoint agreement (drift is
    the residual) rather than local graph sufficiency.
    """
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
        sparql = row.get("sparql", "")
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
                # N4: first bound projection variable per row (gold flattening).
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
    ap.add_argument("--out", required=True, help="eval dir (gold.jsonl lives here)")
    ap.add_argument("--no-build", action="store_true", help="reuse existing snapshot.nt")
    ap.add_argument("--mode", default="snapshot", choices=["snapshot", "live"])
    ap.add_argument("--workers", type=int, default=4)
    args = ap.parse_args()
    gold = [json.loads(l) for l in open(args.gold, encoding="utf-8") if l.strip()]
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    snap = out / "snapshot.nt"
    if args.mode == "live":
        preds = execute_live(gold, args.workers)
    else:
        if not args.no_build:
            build_snapshot(gold, snap)
        preds = execute(gold, snap)
    with open(out / "pred.jsonl", "w", encoding="utf-8") as f:
        for p in preds:
            f.write(json.dumps({"id": p["id"], "answers": p["answers"]}) + "\n")
    errs = sum(1 for p in preds if "error" in p)
    print(f"wrote {out / 'pred.jsonl'} ({len(preds)} rows, {errs} engine errors)")
    for p in preds:
        if "error" in p:
            print(f"  {p['id']}: {p['error']}")


if __name__ == "__main__":
    main()
