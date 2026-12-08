#!/usr/bin/env python3
"""Real relation linker: question -> (predicate, direction) via KB schema.

Replaces per-template `if "creator" in q` substring lists with scoring
against `relation_schema.json`. No LLM. Four pluggable scorers:

  bm25   - pure-python Okapi BM25 over predicate alias documents (no deps)
  tfidf  - pure-python TF-IDF cosine over predicate alias documents (numpy only)
  potion - minishlab/potion-base-8M static embeddings via `model2vec`
  minilm - sentence-transformers/all-MiniLM-L6-v2 via `transformers`+torch

Direction is resolved by KB probe (which side of the triple the linked
entity sits on), not by regexes — the general principle from Phase E1.

Usage:
  from relation_linker import RelationLinker
  linker = RelationLinker()  # or RelationLinker(scorer="bm25")
  pred, direction, scores = linker.link(question, entity, subj_has, obj_has)
"""

from __future__ import annotations

import json
import math
import re
from pathlib import Path

SCHEMA_PATH = Path(__file__).with_name("relation_schema.json")


STOPWORDS = frozenset(
    ("a an the which what who whom whose how when where why is are was were be been being "
     "do does did done have has had can could would should will shall may might "
     "in on of for by to from with as at or and the film films movie movies "
     "name list give show tell me").split()
)


def tokenize(text: str) -> list[str]:
    return re.findall(r"[a-z]+", text.lower())


def content_tokens(text: str) -> list[str]:
    """Stemmed non-stopword tokens — so 'which movie did' can't outvote 'write'."""
    return [stem(t) for t in tokenize(text) if t not in STOPWORDS]


def stem(tok: str) -> str:
    # Tiny deterministic stemmer: collapse write/wrote/written/writing,
    # star/stars/starred, direct/directed/director, etc. No NLTK dep.
    irregular = {
        "wrote": "writ",
        "written": "writ",
        "writing": "writ",
        "writes": "writ",
        "stars": "star",
        "starred": "star",
        "starring": "star",
        "actor": "act",
        "actors": "act",
        "acting": "act",
        "acted": "act",
        "appears": "appear",
        "appeared": "appear",
        "directed": "direct",
        "director": "direct",
        "directs": "direct",
        "writers": "writer",
        "genres": "genre",
        "topics": "topic",
        "terms": "term",
        "words": "word",
        "tags": "tag",
        "languages": "languag",
        "language": "languag",
        "describes": "describ",
        "described": "describ",
        "describ": "describ",
    }
    if tok in irregular:
        return irregular[tok]
    for suffix in ("ing", "ed", "es", "s"):
        if len(tok) > len(suffix) + 2 and tok.endswith(suffix):
            return tok[: -len(suffix)]
    return tok


def template_of(question: str) -> str:
    """Question with [Entity] removed, so entity names can't trigger rules."""
    return re.sub(r"\[.*?\]", " ", question.lower())


def load_schema(path: Path = SCHEMA_PATH) -> list[dict]:
    with open(path, encoding="utf-8") as f:
        return json.load(f)["predicates"]


class LexicalIndex:
    """Shared token stats for BM25 + TF-IDF over the 7 predicate documents."""

    def __init__(self, predicates: list[dict]):
        self.predicates = predicates
        self.docs: list[list[str]] = []
        for p in predicates:
            text = " ".join([p["predicate"].replace("_", " "), p["description"], *p["aliases"]])
            self.docs.append(content_tokens(text))
        self.N = len(self.docs)
        self.df: dict[str, int] = {}
        for doc in self.docs:
            for tok in set(doc):
                self.df[tok] = self.df.get(tok, 0) + 1
        # TF-IDF vectors (l2-normalized) for cosine
        self.vocab = sorted(self.df)
        self.tok2i = {t: i for i, t in enumerate(self.vocab)}
        self.idf = {t: math.log(1 + (self.N - df + 0.5) / (df + 0.5)) for t, df in self.df.items()}
        self.doc_tfidf = [self._tfidf_vec(doc) for doc in self.docs]
        self.doc_len = [len(d) for d in self.docs]
        self.avg_len = sum(self.doc_len) / max(1, self.N)

    def _tfidf_vec(self, tokens: list[str]) -> list[float]:
        from collections import Counter

        tf = Counter(tokens)
        vec = [0.0] * len(self.vocab)
        for tok, c in tf.items():
            i = self.tok2i.get(tok)
            if i is not None:
                vec[i] = (1 + math.log(c)) * self.idf[tok]
        n = math.sqrt(sum(v * v for v in vec)) or 1.0
        return [v / n for v in vec]

    def query_tfidf(self, tokens: list[str]) -> list[float]:
        return self._tfidf_vec(tokens)

    def bm25(self, tokens: list[str], k1: float = 1.2, b: float = 0.75) -> list[float]:
        from collections import Counter

        tf = Counter(tokens)
        scores = []
        for doc, dl in zip(self.docs, self.doc_len):
            from collections import Counter as C

            dtf = C(doc)
            s = 0.0
            for tok in tf:
                if tok not in dtf:
                    continue
                idf = self.idf.get(tok, 0.0)
                f = dtf[tok]
                denom = f + k1 * (1 - b + b * dl / self.avg_len)
                s += idf * (f * (k1 + 1) / denom)
            scores.append(s)
        return scores

    def tfidf_cosine(self, tokens: list[str]) -> list[float]:
        q = self.query_tfidf(tokens)
        return [sum(a * b for a, b in zip(q, d)) for d in self.doc_tfidf]


class RelationLinker:
    def __init__(self, scorer: str = "fusion", schema_path: Path = SCHEMA_PATH):
        self.predicates = load_schema(schema_path)
        self.names = [p["predicate"] for p in self.predicates]
        self.index = LexicalIndex(self.predicates)
        self.scorer = scorer
        self._potion = None
        self._potion_failed: str | None = None
        self._minilm = None
        self._minilm_failed: str | None = None

    # -- embedding backends (lazy, optional) -----------------------------
    def _potion_encode(self, texts: list[str]):
        if self._potion is None and self._potion_failed is None:
            try:
                from model2vec import StaticModel

                self._potion = StaticModel.from_pretrained("minishlab/potion-base-8M")
            except Exception as e:  # offline / no model cache -> graceful fallback
                self._potion_failed = str(e)[:200]
                self._potion = None
        if self._potion is None:
            return None
        import numpy as np

        vecs = self._potion.encode(texts)
        vecs = np.asarray(vecs, dtype=float)
        norms = np.linalg.norm(vecs, axis=1, keepdims=True)
        norms[norms == 0] = 1.0
        return vecs / norms

    def _minilm_encode(self, texts: list[str]):
        if self._minilm is None and self._minilm_failed is None:
            try:
                import torch
                from transformers import AutoModel, AutoTokenizer

                tok = AutoTokenizer.from_pretrained("sentence-transformers/all-MiniLM-L6-v2")
                mod = AutoModel.from_pretrained("sentence-transformers/all-MiniLM-L6-v2")
                mod.eval()
                self._minilm = (tok, mod, torch)
            except Exception as e:
                self._minilm_failed = str(e)[:200]
                self._minilm = None
        if self._minilm is None:
            return None
        import numpy as np

        tok, mod, torch = self._minilm
        with torch.no_grad():
            enc = tok(texts, padding=True, truncation=True, return_tensors="pt")
            out = mod(**enc).last_hidden_state
            mask = enc["attention_mask"].unsqueeze(-1).float()
            vecs = (out * mask).sum(1) / mask.sum(1).clamp(min=1e-6)
            vecs = vecs.cpu().numpy().astype(float)
            norms = np.linalg.norm(vecs, axis=1, keepdims=True)
            norms[norms == 0] = 1.0
            return vecs / norms

    def _pred_texts(self) -> list[str]:
        if not hasattr(self, "_pred_texts_cache"):
            self._pred_texts_cache = [
                p["predicate"].replace("_", " ") + " " + p["description"] + " " + " ".join(p["aliases"])
                for p in self.predicates
            ]
        return self._pred_texts_cache

    def _embedding_scores(self, query: str) -> dict[str, list[float] | None]:
        pred_texts = self._pred_texts()
        out: dict[str, list[float] | None] = {"potion": None, "minilm": None}
        want = {
            "bm25": set(),
            "tfidf": set(),
            "potion": {"potion"},
            "minilm": {"minilm"},
            "fusion": {"potion"},
            "fusion-minilm": {"potion", "minilm"},
            "all": {"potion", "minilm"},
        }.get(self.scorer, {"potion"})
        for key, enc in (("potion", self._potion_encode), ("minilm", self._minilm_encode)):
            if key not in want:
                continue
            try:
                # Cache predicate vectors: only the query is encoded per question.
                cache_attr = f"_{key}_pred_vecs"
                pred_vecs = getattr(self, cache_attr, None)
                if pred_vecs is None:
                    pred_vecs = enc(pred_texts)
                    setattr(self, cache_attr, pred_vecs)
                q_vec = enc([query])
            except Exception:
                q_vec, pred_vecs = None, None
            if q_vec is not None and pred_vecs is not None:
                q = q_vec[0]
                out[key] = [float(q @ v) for v in pred_vecs]
        return out

    # -- public API -------------------------------------------------------
    def score(self, question: str) -> dict[str, list[float]]:
        toks = content_tokens(template_of(question))
        if not toks:  # degenerate template (entity only) -> no signal
            toks = [stem(t) for t in tokenize(template_of(question))]
        scores: dict[str, list[float]] = {
            "bm25": self.index.bm25(toks),
            "tfidf": self.index.tfidf_cosine(toks),
        }
        emb = self._embedding_scores(template_of(question))
        if emb["potion"] is not None:
            scores["potion"] = emb["potion"]
        if emb["minilm"] is not None:
            scores["minilm"] = emb["minilm"]
        return scores

    @staticmethod
    def _norm(vals: list[float]) -> list[float]:
        lo, hi = min(vals), max(vals)
        if hi <= lo:
            return [0.0 for _ in vals]
        return [(v - lo) / (hi - lo) for v in vals]

    def link(
        self,
        question: str,
        subj_has: dict[str, bool] | None = None,
        obj_has: dict[str, bool] | None = None,
    ) -> tuple[str, str, dict[str, list[float]]]:
        """Return (predicate, direction_hint, all_scores).

        direction_hint is 'forward' (entity is subject, e.g. film->actors)
        or 'reverse' (entity is object, e.g. tag->films). The caller MUST
        still apply the KB probe to flip when only one side exists; this
        hint only breaks ties when both sides exist.
        """
        scores = self.score(question)
        # Fusion over whatever scorers are active/available.
        if self.scorer in scores:
            fused = self._norm(scores[self.scorer])
        elif self.scorer == "all":  # everything available (slow: includes MiniLM)
            fused = [0.0] * len(self.names)
            weights: dict[str, float] = {"bm25": 0.5, "tfidf": 0.5}
            if "potion" in scores:
                weights = {"bm25": 0.35, "tfidf": 0.35, "potion": 0.30}
            if "minilm" in scores:
                weights = {**weights, "minilm": 0.25}
                s = sum(weights.values())
                weights = {k: v / s for k, v in weights.items()}
            for key, w in weights.items():
                if key in scores:
                    for i, v in enumerate(self._norm(scores[key])):
                        fused[i] += w * v
        else:  # fusion (default): fast lexical + static Potion, no MiniLM forward pass
            fused = [0.0] * len(self.names)
            weights: dict[str, float] = {"bm25": 0.5, "tfidf": 0.5}
            if "potion" in scores:
                weights = {"bm25": 0.4, "tfidf": 0.4, "potion": 0.2}
            if self.scorer == "fusion-minilm" and "minilm" in scores:
                weights = {**weights, "minilm": 0.25}
                s = sum(weights.values())
                weights = {k: v / s for k, v in weights.items()}
            for key, w in weights.items():
                if key in scores:
                    for i, v in enumerate(self._norm(scores[key])):
                        fused[i] += w * v
        best = max(range(len(self.names)), key=lambda i: fused[i])
        pred = self.names[best]
        # Tie-break hint: "X about/described by" style questions query
        # tag->films (reverse); everything else defaults forward and lets
        # the KB probe decide (see answer_one in metaqa_baseline.py).
        ql = template_of(question)
        reverse_cues = ("about", "described by", "described with", "can be described")
        direction = "reverse" if any(c in ql for c in reverse_cues) and pred == "has_tags" else "forward"
        if subj_has is not None and obj_has is not None:
            if obj_has.get(pred) and not subj_has.get(pred):
                direction = "reverse"
            elif subj_has.get(pred) and not obj_has.get(pred):
                direction = "forward"
        return pred, direction, scores
