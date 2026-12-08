#!/usr/bin/env python3
"""2WikiMultiHopQA canonical fetcher (Fix ladder for E4, no LLM).

Plan id `xanhho/2WikiMultihopQA` is a dataset *script*
(`2WikiMultihopQA.py`), which modern `datasets` refuses to load
("Dataset scripts are no longer supported") -- same disease as E2's
gated QALD id and E3's lc_quad script. Gold comes from the equivalent
parquet mirror `framolfese/2WikiMultihopQA` (same COLING 2020 content,
repackaged in HotpotQA schema; validation split = dev 12,576, test
answers hidden upstream just like the official release).

Each gold row: {"id", "question", "answers"[1], "type",
  "supporting_facts" {title:[], sent_id:[]},
  "evidences" [[subj, rel, obj]...],
  "context" {title:[], sentences:[[]]}}
`context` (10 paragraphs: gold + distractors) is *input*, not label --
the system under test retrieves from it. Never rewrite gold answers.

Usage:
  python3 scripts/wikimultihop_fetch.py --limit 10 --out data/evals/wikimultihopqa10
  python3 scripts/wikimultihop_fetch.py --limit 0 --out data/evals/wikimultihopqa_full  # 0 = full dev
"""
import argparse
import json
from pathlib import Path


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--limit", type=int, default=10, help="0 = full dev (12,576)")
    ap.add_argument("--out", required=True)
    args = ap.parse_args()

    from datasets import load_dataset

    ds = load_dataset("framolfese/2WikiMultihopQA", split="validation")
    rows = []
    for r in ds:
        rows.append({
            "id": str(r["id"]),
            "question": r["question"] or "",
            "answers": [str(r["answer"] or "")],
            "type": r["type"] or "",
            "supporting_facts": {
                "title": list(r["supporting_facts"]["title"]),
                "sent_id": list(r["supporting_facts"]["sent_id"]),
            },
            "evidences": [list(e) for e in (r["evidences"] or [])],
            "context": {
                "title": list(r["context"]["title"]),
                "sentences": [list(s) for s in r["context"]["sentences"]],
            },
        })
        if args.limit and args.limit > 0 and len(rows) >= args.limit:
            break

    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    with open(out / "gold.jsonl", "w", encoding="utf-8") as f:
        for row in rows:
            f.write(json.dumps(row, ensure_ascii=False) + "\n")
    (out / "source.txt").write_text(
        "framolfese/2WikiMultihopQA (parquet mirror of Alab-NII/2wikimultihop COLING 2020; "
        "plan id xanhho/2WikiMultihopQA is a dataset script modern `datasets` refuses to load)\n"
        "split: validation (= dev 12,576; test answers hidden upstream)\n"
        "license: Apache-2.0 (mirror card; original Alab-NII/2wikimultihop Apache-2.0)\n",
        encoding="utf-8",
    )
    print(f"wrote {out / 'gold.jsonl'} ({len(rows)} rows)")


if __name__ == "__main__":
    main()
