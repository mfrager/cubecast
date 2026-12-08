#!/usr/bin/env python3
"""Normalize LC-QuAD 2.0 English gold from the authoritative upstream JSON.

Source: AskNowQA/LC-QuAD2.0 (GitHub master, CC-BY-4.0), files
  dataset/train.json (24,180 rows) + dataset/test.json (6,046 rows).
Why not HF: the plan's HF id (mohnish/lc_quad) is a dataset *script*
(lc_quad.py), which modern `datasets` refuses to load
("Dataset scripts are no longer supported"). Upstream GitHub is the
paper's canonical release with identical content (same uids/questions/
SPARQL shown on the HF card).

Upstream ships NO recorded answers (`"answer": []` on all 30,226 rows):
the dataset pairs each question with its SPARQL only. So gold rows carry
the SPARQL + template metadata, and scoring is oracle-execution based
(see scripts/lcquad_baseline.py + design/graphrag/eval_phase3_report.md):
  - primary gate: gold SPARQL parses + executes without engine error
    (certifies the SPARQL-exact path over all 13 template groups:
    qualifiers p:/ps:/pq:, FILTER comparatives/string/date, COUNT,
    ASK booleans, ORDER BY/LIMIT ranking, multi-hop chains);
  - diagnostics: live-WDQS non-empty rate + snapshot-vs-live agreement.

Gold row: {"id", "question", "paraphrase", "sparql", "answers": [],
           "qtype" (select|ask|count), "template_id", "template",
           "subgraph", "source"}.

Usage:
  python3 scripts/lcquad_fetch.py --limit 10 --out data/evals/lcquad2
  python3 scripts/lcquad_fetch.py --limit 0 --out data/evals/lcquad2_full
"""

from __future__ import annotations

import argparse
import json
import urllib.request
from pathlib import Path

BASE = "https://raw.githubusercontent.com/AskNowQA/LC-QuAD2.0/master/dataset/"
FILES = ["train.json", "test.json"]
UA = {"User-Agent": "ontology-eval/1.0 (research; no-LLM eval)"}


def download(name: str, cache: Path) -> Path:
    dest = cache / f"lcquad2_{name}"
    if dest.exists():
        return dest
    cache.mkdir(parents=True, exist_ok=True)
    req = urllib.request.Request(BASE + name, headers=UA)
    with urllib.request.urlopen(req, timeout=300) as r, open(dest, "wb") as f:
        f.write(r.read())
    return dest


def qtype_of(sparql: str) -> str:
    u = sparql.upper()
    if "COUNT" in u:
        return "count"
    if u.lstrip().startswith("ASK"):
        return "ask"
    return "select"


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--limit", type=int, default=10)
    ap.add_argument("--out", default="data/evals/lcquad2")
    ap.add_argument("--cache", default="/tmp")
    args = ap.parse_args()

    rows: list[dict] = []
    for name in FILES:
        data = json.loads(download(name, Path(args.cache)).read_text(encoding="utf-8"))
        for r in data:
            sparql = (r.get("sparql_wikidata") or "").strip()
            if not sparql:
                continue
            rows.append({
                "id": f"lcquad2-{name.split('.')[0]}-{r.get('uid')}",
                "question": r.get("question", "") or "",
                "paraphrase": r.get("paraphrased_question", "") or "",
                "sparql": sparql,
                "answers": [],
                "qtype": qtype_of(sparql),
                "template_id": str(r.get("template_id", "")),
                "template": r.get("template", "") or "",
                "subgraph": r.get("subgraph", "") or "",
                "source": f"AskNowQA/LC-QuAD2.0#{name}",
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
        "AskNowQA/LC-QuAD2.0 master dataset/{train,test}.json "
        "(CC-BY-4.0); upstream ships SPARQL only, no recorded answers; "
        f"rows={len(rows)}\n",
        encoding="utf-8",
    )
    print(f"wrote {out / 'gold.jsonl'} ({len(rows)} rows)")


if __name__ == "__main__":
    main()
