#!/usr/bin/env python3
"""Deterministic no-LLM MetaQA 1-hop baseline: KB lookup + entity resolve.

Equivalent to executing against Oxigraph:
  person->films: SELECT ?s WHERE { ?s starred_actors "Person" }
  film->actors:  SELECT ?o WHERE { "Film" starred_actors ?o }
  (same shape for directed_by / written_by / in_language / has_genre / release_year)

Reads kb/kb.txt (subject|relation|object) + gold.jsonl, writes pred.jsonl.
No LLM, never reads gold answers for prediction. Relation mapping is done
by scripts/relation_linker.py against scripts/relation_schema.json
(BM25 / TF-IDF / potion / minilm), not by per-template `if` chains.

Usage:
  python3 scripts/metaqa_baseline.py --gold data/evals/metaqa/gold.jsonl --out data/evals/metaqa/pred10.jsonl
  python3 scripts/metaqa_baseline.py --gold ... --out ... --linker bm25|tfidf|potion|minilm|fusion
"""
import argparse
import json
import re
import sys
from collections import defaultdict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))

try:
    from relation_linker import RelationLinker
except Exception:
    RelationLinker = None  # type: ignore

_LINKER_CACHE: dict[str, object] = {}


def get_linker(scorer: str):
    if RelationLinker is None:
        return None
    if scorer not in _LINKER_CACHE:
        _LINKER_CACHE[scorer] = RelationLinker(scorer=scorer)
    return _LINKER_CACHE[scorer]


def norm(s: str) -> str:
    return str(s).strip().lower()


def load_kb():
    from huggingface_hub import hf_hub_download
    kb = hf_hub_download("camazlucas/MetaQA", filename="kb/kb.txt", repo_type="dataset")
    subj_index = defaultdict(list)  # norm(subject) -> [(pred, object_raw)]
    obj_index = defaultdict(list)   # norm(object) -> [(pred, subject_raw)]
    with open(kb, encoding="utf-8") as f:
        for line in f:
            line = line.rstrip("\n")
            if not line:
                continue
            parts = line.split("|")
            if len(parts) != 3:
                continue
            s, p, o = parts
            subj_index[norm(s)].append((norm(p), o))
            obj_index[norm(o)].append((norm(p), s))
    return subj_index, obj_index


def detect_predicate(question: str, entity: str) -> tuple[str, str]:
    """Legacy keyword fallback (kept for --linker legacy and tests).

    Includes the Phase E1 template-gap fixes: term/applicable -> has_tags,
    creator/script -> written_by, writ/story -> written_by, about/described
    handled with KB probe below.
    """
    template = re.sub(r"\[.*?\]", " ", question.lower())
    q = norm(template)
    # film -> cast / crew
    if any(k in q for k in ("which actors", "starred who", "who stars in", "who starred in", "who acted in", "who are the actors", "actors in")):
        return ("forward", "starred_actors")
    if "director" in q or "directed" in q:
        if any(k in q for k in ("film", "movie", "director of", "directed the", "who", "which person", "the director")):
            return ("forward", "directed_by")
        return ("reverse", "directed_by")
    if any(k in q for k in ("writer", "written", "wrote", "writ", "author", "creator", "script", "story")):
        if re.search(r"wrote \[|writer of \[|author of \[|written .*\[|creator .*\[|write the story for \[|story for \[", question.lower()) or question.lower().startswith(("who wrote", "who was the writer", "who is the author", "who is the writer", "who is the creator", "which screenwriter")):
            return ("forward", "written_by")
        return ("reverse", "written_by")
    if "language" in q:
        return ("forward", "in_language")
    if "genre" in q or "what sort of" in q or "what kind of" in q or "what type of" in q:
        return ("forward", "has_genre")
    if any(k in q for k in ("describ", "topic", "words", "term", "applicable", "about")):
        if re.search(r"about \[|described by \[|described with \[", question.lower()):
            return ("reverse", "has_tags")
        return ("forward", "has_tags")
    if "year" in q or "release" in q or "when " in q:
        return ("forward", "release_year")
    if any(k in q for k in ("appear", "star in", "stars in", "act in", "acted in", "actor in")):
        return ("reverse", "starred_actors")
    if "direct" in q:
        return ("reverse", "directed_by")
    return ("forward", "starred_actors")


_WD_CACHE: dict | None = None


def load_wd_cache(path: str = "data/evals/metaqa_full/wikidata_cache.json") -> dict:
    global _WD_CACHE
    if _WD_CACHE is None:
        try:
            p = Path(path)
            if not p.is_absolute():
                p = Path(__file__).parent.parent / p
            blob = json.loads(p.read_text())
            _WD_CACHE = blob.get("titles", {})
        except Exception:
            _WD_CACHE = {}
    return _WD_CACHE


def answer_one(question: str, entity: str, subj_index, obj_index, linker=None, sense_policy: str = "none", wd_join: bool = True):
    ent = norm(entity)
    if linker is not None:
        subj_rows = subj_index.get(ent, [])
        obj_rows = obj_index.get(ent, [])
        subj_has = {p: True for p, _ in subj_rows}
        obj_has = {p: True for p, _ in obj_rows}
        # Fill missing predicates as False so linker sees the full schema.
        for name in linker.names:
            subj_has.setdefault(name, False)
            obj_has.setdefault(name, False)
        pred, direction, _ = linker.link(question, subj_has=subj_has, obj_has=obj_has)
    else:
        direction, pred = detect_predicate(question, entity)
    # KB-probed direction for ALL predicates. Prefer whichever side exists.
    subj_has_flag = any(p == pred for p, _ in subj_index.get(ent, []))
    obj_has_flag = any(p == pred for p, _ in obj_index.get(ent, []))
    if obj_has_flag and not subj_has_flag:
        direction = "reverse"
    elif subj_has_flag and not obj_has_flag:
        direction = "forward"
    if direction == "forward":
        answers = sorted({o for p, o in subj_index.get(ent, []) if p == pred})
    else:
        answers = sorted({s for p, s in obj_index.get(ent, []) if p == pred})
    # Fix 1: sense partition for multi-year titles (remake-union shape).
    # Priority: Wikidata per-film cast/director/writer sets (exact external
    # ground truth); fallback: temporal-collaboration career partition.
    # Needs >=2 sense years >=10 apart and >=2 answers to split.
    if sense_policy != "none" and direction == "forward" and len(answers) >= 2 \
            and pred in ("starred_actors", "directed_by", "written_by"):
        try:
            from sense_partition import film_sense_years, partition, person_career, select
            years = film_sense_years(subj_index, entity)
            if len(years) >= 2 and years[-1] - years[0] >= 10:
                clusters = None
                if wd_join:
                    wd = load_wd_cache()
                    slot = wd.get(ent)
                    if slot and all(str(y) in slot and slot[str(y)].get("qids") for y in years):
                        key = {"starred_actors": "cast", "directed_by": "directors",
                               "written_by": "writers"}[pred]
                        wd_sets = {y: {norm(n) for n in slot[str(y)].get(key, [])} for y in years}
                        if all(wd_sets[y] for y in years):
                            trial: dict[int, list[str]] = {y: [] for y in years}
                            leftover: list[str] = []
                            for a in answers:
                                hits = [y for y in years if norm(a) in wd_sets[y]]
                                if len(hits) == 1:
                                    trial[hits[0]].append(a)
                                else:
                                    leftover.append(a)
                            # Attach leftovers (not in WD: KB-only names) via
                            # career timing; drop only if every answer placed.
                            if leftover:
                                def career_fn(x, _e=entity):
                                    return person_career(obj_index, subj_index, x, exclude_title=_e)
                                rest = partition(years, leftover, career_fn)
                                for y in years:
                                    trial[y].extend(rest.get(y, []))
                            if sum(len(v) for v in trial.values()) == len(answers) \
                                    and all(len(v) for v in trial.values()):
                                clusters = trial
                if clusters is None:
                    def career_fn(a, _e=entity):
                        return person_career(obj_index, subj_index, a, exclude_title=_e)
                    trial = partition(years, answers, career_fn)
                    assigned = sum(len(v) for v in trial.values())
                    if assigned == len(answers) and all(len(v) for v in trial.values()):
                        clusters = trial
                if clusters:
                    picked = select(clusters, sense_policy)
                    if picked:
                        answers = sorted(picked)
        except Exception:
            pass
    return answers


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--gold", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--limit", type=int, default=0)
    ap.add_argument("--linker", default="fusion",
                    choices=["fusion", "all", "fusion-minilm", "bm25", "tfidf", "potion", "minilm", "legacy"],
                    help="relation scorer; legacy = old keyword chain; fusion = bm25+tfidf+potion (fast)")
    ap.add_argument("--sense", default="none", choices=["none", "earliest", "latest", "largest"],
                    help="Fix 1: partition multi-year title unions by career timing, pick one sense")
    ap.add_argument("--wd-join", dest="wd_join", action="store_true", default=True,
                    help="prefer Wikidata per-film sets for partition (needs wikidata_cache.json)")
    ap.add_argument("--no-wd-join", dest="wd_join", action="store_false",
                    help="disable Wikidata partition, career timing only")
    args = ap.parse_args()

    gold = []
    with open(args.gold, encoding="utf-8") as f:
        for line in f:
            line = line.strip()
            if line:
                gold.append(json.loads(line))
    if args.limit and args.limit > 0:
        gold = gold[: args.limit]

    subj_index, obj_index = load_kb()
    linker = None if args.linker == "legacy" else get_linker(args.linker)
    if args.linker != "legacy" and linker is None:
        print("relation_linker unavailable, falling back to legacy keywords", file=sys.stderr)

    out = Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    with out.open("w", encoding="utf-8") as f:
        for g in gold:
            q = g.get("question", "")
            m = re.search(r"\[(.*?)\]", q)
            ent = m.group(1) if m else (g.get("q_entity") or [""])[0]
            preds = answer_one(q, ent, subj_index, obj_index, linker, args.sense, args.wd_join) if ent else []
            f.write(json.dumps({"id": g["id"], "answers": preds}) + "\n")
    print(f"wrote {out} ({len(gold)} rows, linker={args.linker}, sense={args.sense})")


if __name__ == "__main__":
    main()
