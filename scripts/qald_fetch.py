#!/usr/bin/env python3
"""Normalize QALD-9-plus English gold from the authoritative upstream JSON.

Source: KGQA/QALD_9_plus (GitHub master, CC-BY-4.0), files
  data/qald_9_plus_{train,test}_{wikidata,dbpedia}.json
Why not HF: the plan's HF id (casey-martin/qald_9_plus) is currently
ungated/inaccessible (401/DatasetNotFoundError); the Ayushiii1 mirror fails
to parse. Upstream GitHub is the paper's canonical release, same content:
507 wikidata EN question ids (371 train + 136 test).

Gold row: {"id", "question" (first EN string), "sparql", "answers" [str],
           "qtype" (select|ask|count), "source"}.
Answers flatten bindings to value strings: URIs stay full IRIs, literals
use lexical form, lang tags dropped (eval normalize is lowercase-trim).

Usage:
  python3 scripts/qald_fetch.py --limit 10 --out data/evals/qald9plus
  python3 scripts/qald_fetch.py --limit 0 --out data/evals/qald9plus_full
"""

from __future__ import annotations

import argparse
import json
import urllib.request
from pathlib import Path

BASE = "https://raw.githubusercontent.com/KGQA/QALD_9_plus/master/data/"
FILES = [
    "qald_9_plus_train_wikidata.json",
    "qald_9_plus_test_wikidata.json",
]
UA = {"User-Agent": "ontology-eval/1.0 (research; no-LLM eval)"}


def download(name: str, cache: Path) -> Path:
    dest = cache / name
    if dest.exists():
        return dest
    cache.mkdir(parents=True, exist_ok=True)
    req = urllib.request.Request(BASE + name, headers=UA)
    with urllib.request.urlopen(req, timeout=120) as r, open(dest, "wb") as f:
        f.write(r.read())
    return dest


def binding_value(cell: dict) -> str | None:
    """One SPARQL JSON binding cell -> plain string for exact-set scoring."""
    if not isinstance(cell, dict):
        return None
    if cell.get("type") == "uri":
        return (cell.get("value") or "").strip() or None
    if "value" in cell:
        return str(cell["value"]).strip() or None
    return None


def flatten_answers(entry: dict) -> tuple[list[str], str]:
    """(answer strings, qtype). ASK rows carry boolean answers."""
    answers = entry.get("answers") or []
    if not answers:
        return [], "select"
    first = answers[0]
    if isinstance(first, dict) and "boolean" in first:
        return [str(bool(first["boolean"])).lower()], "ask"
    out: list[str] = []
    try:
        for b in first["results"]["bindings"]:
            if not isinstance(b, dict):
                continue
            for _var, cell in b.items():
                v = binding_value(cell)
                if v is not None:
                    out.append(v)
                    break  # one value per binding row (single-projection QALD)
    except (KeyError, TypeError):
        pass
    return out, "select"


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--limit", type=int, default=10)
    ap.add_argument("--out", default="data/evals/qald9plus")
    ap.add_argument("--cache", default="/tmp")
    args = ap.parse_args()

    rows: list[dict] = []
    for name in FILES:
        data = json.loads(download(name, Path(args.cache)).read_text(encoding="utf-8"))
        for q in data.get("questions", []):
            en = [x.get("string", "") for x in q.get("question", []) if x.get("language") == "en"]
            if not en:
                continue
            sparql = (q.get("query") or {}).get("sparql", "") or ""
            answers, qtype = flatten_answers(q)
            if "COUNT" in sparql.upper():
                qtype = "count"
            rows.append({
                "id": f"qald9plus-{q.get('id', len(rows))}",
                "question": en[0],
                "sparql": sparql,
                "answers": answers,
                "qtype": qtype,
                "source": name,
            })
            if args.limit and len(rows) >= args.limit:
                break
        if args.limit and len(rows) >= args.limit:
            break

    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    with open(out / "gold.jsonl", "w", encoding="utf-8") as f:
        for r in rows:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")
    (out / "source.txt").write_text(
        f"KGQA/QALD_9_plus master {','.join(FILES)} (CC-BY-4.0); rows={len(rows)}\n",
        encoding="utf-8",
    )
    print(f"wrote {out / 'gold.jsonl'} ({len(rows)} rows)")


if __name__ == "__main__":
    main()
