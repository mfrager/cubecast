#!/usr/bin/env python3
"""Fetch a GraphRAG eval benchmark from HuggingFace and normalize to gold.jsonl.

No LLM access. Each output line: {"id": str, "question": str, "answers": [str], ...}

Evals (see design/graphrag/graphrag_eval_plan.md):
  metaqa         camazlucas/MetaQA (+ structured mirror mhivanov123/metaqa-3hop)
  qald9plus      casey-martin/qald_9_plus (en filter)
  lcquad2        mohnish/lc_quad
  wikimultihopqa xanhho/2WikiMultihopQA (dev split; test answers hidden upstream)

Usage:
  python3 scripts/eval_fetch.py --eval metaqa --limit 10 --out data/evals/metaqa
  python3 scripts/eval_fetch.py --eval qald9plus --limit 100 --out data/evals/qald9plus
  python3 scripts/eval_fetch.py --eval lcquad2 --limit 0 --out data/evals/lcquad2   # 0 = full
"""
import argparse
import json
import sys
from pathlib import Path


def write_jsonl(path: Path, rows):
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("w", encoding="utf-8") as f:
        for row in rows:
            f.write(json.dumps(row, ensure_ascii=False) + "\n")


def cap(rows, limit: int):
    if limit and limit > 0:
        return rows[:limit]
    return rows


def fetch_metaqa(limit: int, out: Path):
    # Phase E1 starts with 1-hop only (plan: add 2-hop/3-hop after 1-hop >= 80%).
    # Source: camazlucas/MetaQA 1-hop/vanilla/qa_test.txt + kb/kb.txt.
    # Format: "question with [Entity]\tanswer1|answer2|..." (vanilla text).
    from huggingface_hub import hf_hub_download
    import re
    qa = hf_hub_download(
        "camazlucas/MetaQA",
        filename="1-hop/vanilla/qa_test.txt",
        repo_type="dataset",
    )
    kb = hf_hub_download("camazlucas/MetaQA", filename="kb/kb.txt", repo_type="dataset")
    rows = []
    with open(qa, encoding="utf-8") as f:
        for i, line in enumerate(f):
            line = line.rstrip("\n")
            if not line.strip():
                continue
            parts = line.split("\t")
            q = parts[0] if parts else ""
            ans = parts[1].split("|") if len(parts) > 1 and parts[1] else []
            m = re.search(r"\[(.*?)\]", q)
            qe = [m.group(1)] if m else []
            rows.append({
                "id": f"metaqa-1hop-{i}",
                "question": q,
                "answers": [a for a in ans if a],
                "q_entity": qe,
            })
            if limit and limit > 0 and len(rows) >= limit:
                break
    rows = cap(rows, limit)
    write_jsonl(out / "gold.jsonl", rows)
    # record KB provenance for the report
    (out / "kb_source.txt").write_text(f"camazlucas/MetaQA kb/kb.txt\nlocal: {kb}\n", encoding="utf-8")
    return len(rows)


def fetch_qald9plus(limit: int, out: Path):
    # Plan id casey-martin/qald_9_plus is currently gated on HF (401);
    # delegate to scripts/qald_fetch.py (canonical KGQA/QALD_9_plus JSON).
    import subprocess
    import sys
    cmd = [sys.executable, str(Path(__file__).parent / "qald_fetch.py"),
           "--limit", str(limit or 0), "--out", str(out)]
    r = subprocess.run(cmd, capture_output=True, text=True)
    if r.returncode != 0:
        raise RuntimeError(f"qald_fetch.py failed: {r.stderr[-2000:]}")
    print(r.stdout.strip())
    import json as _json
    n = sum(1 for _ in open(out / "gold.jsonl", encoding="utf-8"))
    return n


def fetch_lcquad2(limit: int, out: Path):
    # Plan id mohnish/lc_quad is a dataset *script* (lc_quad.py), which
    # modern `datasets` refuses to load; delegate to scripts/lcquad_fetch.py
    # (canonical AskNowQA/LC-QuAD2.0 GitHub JSON, same content).
    import subprocess
    import sys
    cmd = [sys.executable, str(Path(__file__).parent / "lcquad_fetch.py"),
           "--limit", str(limit or 0), "--out", str(out)]
    r = subprocess.run(cmd, capture_output=True, text=True)
    if r.returncode != 0:
        raise RuntimeError(f"lcquad_fetch.py failed: {r.stderr[-2000:]}")
    print(r.stdout.strip())
    print("note: lcquad2 gold carries SPARQL only (upstream ships no recorded answers); scoring is oracle-execution based (see eval_phase3_report.md).", file=sys.stderr)
    import json as _json
    n = sum(1 for _ in open(out / "gold.jsonl", encoding="utf-8"))
    return n


def fetch_wikimultihopqa(limit: int, out: Path):
    # Plan id xanhho/2WikiMultihopQA is a dataset *script*
    # (2WikiMultihopQA.py), which modern `datasets` refuses to load;
    # delegate to scripts/wikimultihop_fetch.py (equivalent parquet mirror
    # framolfese/2WikiMultihopQA, validation = dev 12,576). Same pattern as
    # E2's qald_fetch.py and E3's lcquad_fetch.py delegations.
    import subprocess
    import sys
    cmd = [sys.executable, str(Path(__file__).parent / "wikimultihop_fetch.py"),
           "--limit", str(limit or 0), "--out", str(out)]
    r = subprocess.run(cmd, capture_output=True, text=True)
    if r.returncode != 0:
        raise RuntimeError(f"wikimultihop_fetch.py failed: {r.stderr[-2000:]}")
    print(r.stdout.strip())
    n = sum(1 for _ in open(out / "gold.jsonl", encoding="utf-8"))
    return n


FETCHERS = {
    "metaqa": fetch_metaqa,
    "qald9plus": fetch_qald9plus,
    "lcquad2": fetch_lcquad2,
    "wikimultihopqa": fetch_wikimultihopqa,
}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--eval", required=True, choices=sorted(FETCHERS))
    ap.add_argument("--limit", type=int, default=10, help="0 = full split")
    ap.add_argument("--out", default=None)
    args = ap.parse_args()
    out = Path(args.out or f"data/evals/{args.eval}")
    n = FETCHERS[args.eval](args.limit, out)
    print(f"wrote {out / 'gold.jsonl'} ({n} rows)")


if __name__ == "__main__":
    main()
