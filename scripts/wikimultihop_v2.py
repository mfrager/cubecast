#!/usr/bin/env python3
"""2WikiMultiHopQA v2: deterministic, no LLM, supervised where labelled.

Implements the eight accepted ideas on top of the shipped baseline
(`wikimultihop_baseline.py`, EM 0.5114), which is left untouched:

  #1 context repair    -- rejoin sentences split mid-clause and strip the
                          `word(` markup artifacts before any extraction.
  #2 BM25 scoring      -- length-normalised sentence scores instead of a raw
                          IDF sum (long career summaries were crowding out
                          short biographical sentences).
  #3 sentence ranker   -- logistic model over sentence features, fitted on the
                          dataset's own supporting_facts labels.
  #4 span ranker       -- logistic model over typed candidate spans, fitted on
                          gold answers aligned into the context.
  #5 entity-type gate  -- hop-2 candidates must match the type the relation
                          demands (person/work/place/org).
  #6 relation registry -- one handler per relation instead of a single
                          monolithic dispatcher, so a fix for one cannot
                          silently regress another.
  #8 coref cues        -- possessive-kinship cue features ("his uncle X") so
                          relative references resolve to the named entity.
  #9 corpus index      -- optional open-book title index over the union of all
                          provided contexts (protocol variant, off by default).

Leakage policy: the only labelled data is the eval set itself, so #3/#4 are
scored **cross-fitted** -- every row is predicted by a model that never saw
it -- and the reported number is labelled as such. A true held-out split
would need the upstream train/dev files.

Usage:
  python3 scripts/wikimultihop_v2.py --gold data/evals/wikimultihopqa_full/gold.jsonl \
      --out data/evals/wikimultihopqa_v2 [--no-learned] [--corpus-index]
"""

from __future__ import annotations

import argparse
import json
import math
import re
import sys
from hashlib import md5
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import wikimultihop_baseline as B  # noqa: E402

fold = B.fold
norm = B.normalize_answer
tok = B.tok
content_tokens = B.content_tokens

COUNTRY = B.COUNTRY_NAMES | set(B.DEMONYM_TO_COUNTRY)

# --------------------------------------------------------------------------
# #1 context repair
# --------------------------------------------------------------------------

ARTIFACT_SUBS = (
    (re.compile(r"(\w)\(\s"), r"\1 ("),          # "Marwan I( ca." -> "Marwan I (ca."
    (re.compile(r"\(\s+"), "("),
    (re.compile(r"\(\s*\)"), ""),
    (re.compile(r"\s+([,.;:])"), r"\1"),
)

TERMINAL = re.compile(r"[.!?][\"\u201d\u2019]?\s*$")


def repair_sentences(sents: list[str]) -> list[str]:
    """Rejoin fragments split mid-clause, then normalise markup artifacts.

    A sentence that does not end in terminal punctuation is glued to its
    successor; an unbalanced "(" is carried forward until it closes. This is
    what makes "Zaid al-Rifai (" + "born 27 November 1936 in Amman, Jordan)"
    a single extractable statement.
    """
    out: list[str] = []
    buf = ""
    for s in sents:
        s = s.strip()
        if not s:
            continue
        buf = f"{buf} {s}".strip() if buf else s
        opens = buf.count("(") - buf.count(")")
        if TERMINAL.search(buf) and opens <= 0:
            out.append(buf)
            buf = ""
    if buf:
        out.append(buf)
    repaired = []
    for s in out:
        for pat, rep in ARTIFACT_SUBS:
            s = pat.sub(rep, s)
        repaired.append(re.sub(r"\s+", " ", s).strip())
    return repaired or [""]


def repair_context(gold: dict) -> dict:
    ctx = gold["context"]
    new = {"title": list(ctx["title"]),
           "sentences": [repair_sentences(list(ss)) for ss in ctx["sentences"]]}
    g = dict(gold)
    g["context"] = new
    if "supporting_facts" in gold:
        # sent_id refers to the original split; after rejoin the answering
        # text is in the fragment that absorbs it. Remap by text containment.
        sfs = gold["supporting_facts"]
        remapped = []
        for t, sid in zip(sfs["title"], sfs["sent_id"]):
            if t not in new["title"]:
                remapped.append(-1)
                continue
            orig = ctx["sentences"][ctx["title"].index(t)]
            if sid >= len(orig):
                remapped.append(-1)
                continue
            key = fold(orig[sid])[:40]
            idx = next((i for i, s in enumerate(new["sentences"][new["title"].index(t)])
                        if key and key in fold(s)), -1)
            remapped.append(idx)
        g["supporting_facts"] = {"title": list(sfs["title"]), "sent_id": remapped}
    return g


# --------------------------------------------------------------------------
# #2 BM25 index
# --------------------------------------------------------------------------

class BM25Index(B.DocIndex):
    """DocIndex with BM25 sentence scoring (k1=1.2, b=0.75) over sentences."""

    K1 = 1.2
    B = 0.75

    def __init__(self, gold: dict):
        super().__init__(gold)
        lens = [len(content_tokens(s)) for _, _, s in self.sents]
        self.avgdl = max(1.0, sum(lens) / max(1, len(lens)))
        self.slen = {(t, sid): len(content_tokens(s)) for t, sid, s in self.sents}
        # term -> {sentence key: tf}
        self.tf: dict[str, dict[tuple[str, int], int]] = {}
        for t, sid, s in self.sents:
            for w in content_tokens(s):
                self.tf.setdefault(w, {}).setdefault((t, sid), 0)
                self.tf[w][(t, sid)] += 1
        self.n = max(1, len(self.sents))
        self.df = {w: len(d) for w, d in self.tf.items()}

    def sent_score(self, text: str, qtoks: set[str] | None = None) -> float:
        key = None
        for t, sid, s in self.sents:
            if s is text or s == text:
                key = (t, sid)
                break
        if key is None:
            return super().sent_score(text, qtoks)
        qt = self.q_toks if qtoks is None else qtoks
        dl = self.slen.get(key, 1)
        total = 0.0
        for w in qt:
            f = self.tf.get(w, {}).get(key, 0)
            if not f:
                continue
            df = self.df.get(w, 0)
            idf = math.log(1 + (self.n - df + 0.5) / (df + 0.5))
            total += idf * (f * (self.K1 + 1)) / (
                f + self.K1 * (1 - self.B + self.B * dl / self.avgdl))
        return total


# --------------------------------------------------------------------------
# #5 entity-type gate
# --------------------------------------------------------------------------

WORK_RE = re.compile(
    r"\b(film|movie|song|album|single|novel|book|series|episode|video game|"
    r"television|tv series|mixtape|opera|play|magazine|newspaper|painting|"
    r"sculpture|symphony|musical)\b", re.I)
PERSON_RE = re.compile(
    r"\b(born|died|actor|actress|singer|songwriter|director|producer|writer|"
    r"author|poet|painter|composer|politician|king|queen|prince|princess|"
    r"duke|count|emperor|general|admiral|scientist|philosopher|player|"
    r"footballer|cricketer|athlete|journalist|lawyer|judge|priest|bishop|"
    r"monk|saint|caliph|sultan|governor|minister|president)\b", re.I)
PLACE_RE = re.compile(
    r"\b(city|town|village|county|state|province|region|district|municipality|"
    r"river|mountain|island|lake|country|capital|neighbourhood|neighborhood|"
    r"suburb|parish|commune|department|prefecture|oblast|governorate)\b", re.I)
ORG_RE = re.compile(
    r"\b(company|corporation|organization|organisation|club|team|university|"
    r"college|school|institute|academy|foundation|agency|party|army|regiment|"
    r"band|orchestra|label|studio|network|channel|bank|airline)\b", re.I)


def entity_type(title: str, sents: list[str]) -> str:
    lead = " ".join(sents[:2])
    if not lead:
        return "unknown"
    head = lead[:220]
    if WORK_RE.search(head) and re.search(r"\bis an? |\bwas an? ", head):
        # "X is a 1997 film directed by" -> work, even if a person is named
        if not PERSON_RE.match(head.split(" is ")[0] if " is " in head else head):
            return "work"
    for name, rx in (("person", PERSON_RE), ("place", PLACE_RE), ("org", ORG_RE)):
        if rx.search(head):
            if name == "person" and WORK_RE.search(head) and "film" in head[:80].lower():
                continue
            return name
    if WORK_RE.search(head):
        return "work"
    return "unknown"


RELATION_EXPECTED_TYPE = {
    "director": "person", "composer": "person", "performer": "person",
    "writer": "person", "founder": "person", "mother": "person",
    "father": "person", "spouse": "person", "child": "person",
    "grandparent": "person", "inlaw": "person", "award": "work",
    "birthplace": "place", "deathplace": "place", "workplace": "place",
    "country": "country", "cause": "unknown", "date": "unknown",
    "number": "unknown", "compare": "work", "yesno": "unknown",
}


# --------------------------------------------------------------------------
# #6 relation registry
# --------------------------------------------------------------------------

RELATION_PATTERNS: list[tuple[str, re.Pattern]] = [
    ("compare", re.compile(r"\b(earlier|later|first|oldest|younger|older)\b.*\bor\b", re.I)),
    ("cause", re.compile(r"^(why|what caused|how did .* die)", re.I)),
    ("workplace", re.compile(r"\bwork(s|ed)? (at|for|as)\b|\bemploy|professor at\b", re.I)),
    ("deathplace", re.compile(r"\bplace of death\b|\bwhere did .* die\b|\bwhere was .* died\b", re.I)),
    ("birthplace", re.compile(r"\bplace of birth\b|\bwhere was .* born\b|\bbirthplace\b", re.I)),
    ("grandparent", re.compile(r"\bgrand(mother|father|parent)\b", re.I)),
    ("inlaw", re.compile(r"\b(father|mother|son|daughter|brother|sister)-in-law\b", re.I)),
    ("spouse", re.compile(r"\b(spouse|wife|husband|married to)\b", re.I)),
    ("mother", re.compile(r"\bmother\b", re.I)),
    ("father", re.compile(r"\bfather\b", re.I)),
    ("child", re.compile(r"\b(son|daughter|child)\b", re.I)),
    ("award", re.compile(r"\b(award|prize|medal|honour|honor|won)\b", re.I)),
    ("country", re.compile(r"\b(which|what) (country|nationality)\b|\bis from\b|\bcomes from\b", re.I)),
    ("director", re.compile(r"\bdirector\b|\bdirected by\b", re.I)),
    ("composer", re.compile(r"\bcompos(er|ed by)\b|\bmusic by\b", re.I)),
    ("performer", re.compile(r"\b(performer|singer|artist|recorded by)\b", re.I)),
    ("writer", re.compile(r"\b(writer|author|written by)\b", re.I)),
    ("founder", re.compile(r"\bfounder\b|\bfounded by\b", re.I)),
    ("date", re.compile(r"^(when|what (date|year))\b|\bdate of (birth|death)\b", re.I)),
    ("number", re.compile(r"^how (many|much|long|old|tall|far)\b", re.I)),
]


def relation_of(q: str) -> str:
    ql = q.lower().strip()
    first = (tok(q) or [""])[0]
    if first in B.AUX_YN:
        return "yesno"
    if " or " in ql and re.search(r"\b(which|who)\b", ql):
        return "compare"
    for name, rx in RELATION_PATTERNS:
        if rx.search(ql):
            return name
    return "entity"


# per-relation target cues used by the handlers
TARGET_CUES: dict[str, list[str]] = {
    "director": ["directed by", "director was", "director is", "directed"],
    "composer": ["composed by", "music by", "score by", "composed", "composer"],
    "performer": ["performed by", "recorded by", "by the singer", "singer"],
    "writer": ["written by", "author", "novel by", "written"],
    "founder": ["founded by", "founder"],
    "mother": ["mother", "daughter of", "son of"],
    "father": ["father", "daughter of", "son of"],
    "grandparent": ["mother", "father", "daughter of", "son of", "grandfather",
                    "grandmother"],
    "spouse": ["wife", "husband", "married"],
    "inlaw": ["wife", "husband", "married", "daughter", "son"],
    "child": ["son", "daughter", "child"],
    "cause": ["died", "death", "killed", "from", "of"],
    "birthplace": ["born", "birth", "raised"],
    "deathplace": ["died", "death"],
    "workplace": ["taught", "works", "worked", "professor", "employed", "at"],
    "award": ["award", "won", "prize", "medal", "honour", "honor"],
    "country": ["from", "nationality", "citizen", "born", "based"],
    "date": ["born", "died", "established", "released", "founded"],
    "number": ["born", "died", "population", "length", "height"],
    "entity": ["of", "the", "was", "is"],
}

KINSHIP_CUES = ["mother", "father", "daughter", "son", "wife", "husband",
                "sister", "brother", "uncle", "aunt", "cousin", "nephew",
                "niece", "grandfather", "grandmother", "grandson",
                "granddaughter", "spouse", "married", "widow", "heir"]


# --------------------------------------------------------------------------
# candidate span generation (typed)
# --------------------------------------------------------------------------

CAP = r"[A-Z][\w'\u2019-]+"
MOD = r"(?:of|de|la|le|du|des|von|van|der|den|di|da|del|della|the|and|y|upon)"
NOTNAME = {"The", "In", "He", "She", "It", "His", "Her", "They", "After",
           "During", "On", "At", "This", "That", "Their", "Its", "When",
           "While", "Born", "Also", "However", "Both", "From", "By", "As",
           "With", "And", "But", "For", "A", "An", "Of", "To", "There",
           "These", "Those", "Then", "Later", "Today", "Currently", "Since",
           "Before", "Between", "Among", "Under", "Over", "One", "Two",
           "Three", "New", "Known", "Nicknamed", "His", "Her", "He", "She",
           "Its", "It", "Was", "Were", "Is", "Are", "Has", "Had", "Have"}

NUMRE = (r"\b\d{1,2}\s+[A-Z][a-z]+\s+\d{3,4}\b"
         r"|\b[A-Z][a-z]+\s+\d{1,2},\s*\d{3,4}\b"
         r"|\b\d{3,4}\b"
         r"|\b\d+(?:,\d{3})*(?:\.\d+)?\b")

CAUSE_VOC = (r"cancer|disease|overdose|emphysema|pneumonia|heart attack|"
             r"failure|illness|tuberculosis|infection|injury|stroke|tumou?r|"
             r"poisoning|suicide|murder|assassination|battle|crash|accident|"
             r"fever|aids|hiv|diabetes|hepatitis|palsy|sclerosis|alzheimer|"
             r"parkinson|cholera|plague|malaria|sepsis|embolism|aneurysm|"
             r"dysentery|wounds|combat|old age")


def gen_spans(text: str, want: str) -> list[tuple[str, str]]:
    """Typed candidate spans from one sentence. `want` in
    {NAME,DATE,NUMBER,COUNTRY,CAUSE,TITLE,ANY}."""
    out: list[tuple[str, str]] = []

    def add(t, s):
        s = re.sub(r"\s+", " ", s).strip(" .,;:'\"")
        if len(s) >= 2:
            out.append((t, s))

    if want in ("ANY", "DATE"):
        for m in re.finditer(NUMRE, text):
            add("DATE" if re.search(r"[A-Za-z]", m.group(0)) else "NUMBER", m.group(0))
    if want == "NUMBER":
        for m in re.finditer(NUMRE, text):
            add("NUMBER", m.group(0))
    if want in ("ANY", "TITLE"):
        for m in re.finditer(r"[\"\u201c]([^\"\u201d]{2,70})[\"\u201d]", text):
            add("TITLE", m.group(1))
    if want in ("ANY", "COUNTRY"):
        for m in re.finditer(CAP + r"(?:\s+" + CAP + r"){0,3}", text):
            if fold(m.group(0)) in COUNTRY:
                add("COUNTRY", m.group(0))
    if want in ("ANY", "CAUSE"):
        for m in re.finditer(r"\b((?:[a-z'-]+\s+){0,3}(?:" + CAUSE_VOC + r"))\b", text):
            add("CAUSE", m.group(1))
        for m in re.finditer(r"\b(Battle of " + CAP + r"(?:\s+" + CAP + r")*)", text):
            add("CAUSE", m.group(1))
    if want in ("ANY", "NAME"):
        for m in re.finditer(CAP + r"(?:\s+(?:" + MOD + r"\s+)?" + CAP + r"){0,5}", text):
            s = re.sub(r"\s+", " ", m.group(0)).strip()
            toks = [t for t in s.split() if t and t[0].isalpha()]
            if not toks or toks[0] in NOTNAME:
                continue
            s = re.sub(r"\s+(?:" + MOD + r")$", "", s).strip()
            if len(s) >= 2:
                add("NAME", s)
    seen = set()
    ded = []
    for t, s in out:
        k = (t, fold(s))
        if k in seen:
            continue
        seen.add(k)
        ded.append((t, s))
    return ded


EXPECTED_CLASS = {
    "country": "COUNTRY",
    "cause": "CAUSE",
    "date": "DATE",
    "number": "NUMBER",
    "award": "TITLE",
    "compare": "ANY",
}


def expected_class(rel: str) -> str:
    return EXPECTED_CLASS.get(rel, "ANY")


# --------------------------------------------------------------------------
# logistic regression (stdlib only)
# --------------------------------------------------------------------------

class Logistic:
    def __init__(self, nfeat: int):
        self.w = [0.0] * nfeat
        self.b = 0.0

    def score(self, x: list[float]) -> float:
        z = self.b
        for wi, xi in zip(self.w, x):
            if xi:
                z += wi * xi
        return 1.0 / (1.0 + math.exp(-max(-30.0, min(30.0, z))))

    def fit(self, rows: list[tuple[list[float], int]], epochs: int = 12,
            lr: float = 0.15, l2: float = 1e-3) -> None:
        n = len(rows)
        if not n:
            return
        # balance classes so positives are not drowned
        pos = sum(1 for _, y in rows if y)
        neg = n - pos
        wpos = (n / (2.0 * pos)) if pos else 1.0
        wneg = (n / (2.0 * neg)) if neg else 1.0
        idx = list(range(n))
        for ep in range(epochs):
            # deterministic shuffle
            idx.sort(key=lambda i: md5(f"{ep}:{i}".encode()).hexdigest())
            for i in idx:
                x, y = rows[i]
                p = self.score(x)
                gw = (p - y) * (wpos if y else wneg)
                for k, xi in enumerate(x):
                    if xi:
                        self.w[k] -= lr * (gw * xi + l2 * self.w[k])
                self.b -= lr * gw

    def to_json(self):
        return {"w": self.w, "b": self.b}

    @classmethod
    def from_json(cls, d):
        m = cls(len(d["w"]))
        m.w = list(d["w"])
        m.b = d["b"]
        return m


# --------------------------------------------------------------------------
# feature extraction
# --------------------------------------------------------------------------

def sent_features(rec, title, sid, s, rel, hop1, bridges, bm_rank, bm_score,
                  types, q_toks, sfs_titles) -> list[float]:
    sl = fold(s)
    qi = content_tokens(rec["question"])
    st = set(content_tokens(s))
    cues = TARGET_CUES.get(rel, [])
    cue_hits = sum(1 for c in cues if re.search(r"\b" + re.escape(c) + r"\b", sl))
    kin_hits = sum(1 for c in KINSHIP_CUES if re.search(r"\b" + c + r"\b", sl))
    named = sum(1 for t in rec["context"]["title"]
                if t != title and any(fold(v) in sl for v in B.DocIndex.title_variants(t)))
    n_tok = len(st)
    return [
        1.0 if title == hop1 else 0.0,
        1.0 if title in bridges else 0.0,
        min(bm_rank, 40) / 40.0,
        math.log1p(max(0.0, bm_score)),
        cue_hits / 3.0,
        kin_hits / 3.0,
        min(named, 5) / 5.0,
        (len(st & set(qi)) / max(1.0, len(set(qi)))) if qi else 0.0,
        min(n_tok, 60) / 60.0,
        1.0 if sid == 0 else 0.0,
        min(sid, 12) / 12.0,
        1.0 if re.search(r"\b(1\d{3}|20\d{2})\b", s) else 0.0,
        1.0 if re.search(r"\b(" + CAUSE_VOC + r")\b", sl) else 0.0,
        1.0 if any(fold(c) in sl for c in COUNTRY) else 0.0,
        types.get(title, "unknown") == RELATION_EXPECTED_TYPE.get(rel, "unknown"),
        1.0 if TERMINAL.search(s) else 0.0,
        1.0 if re.search(r"[\"\u201c]", s) else 0.0,
    ]


N_SENT_FEAT = 17


def span_features(rec, rel, cand_type, cand, sentence, sent_rank, n_in_sent):
    sl = fold(sentence)
    fc = fold(cand)
    ql = fold(rec["question"])
    cues = TARGET_CUES.get(rel, [])
    cue_pos = [m.start() for c in cues
               for m in re.finditer(r"\b" + re.escape(c) + r"\b", sl)]
    pos = [m.start() for m in re.finditer(r"\b" + re.escape(fc) + r"\b", sl)]
    dist = min((abs(p - cp) for p in pos for cp in cue_pos), default=10 ** 6)
    want = expected_class(rel)
    nt = len(cand.split())
    return [
        1.0 if cand_type == "NAME" else 0.0,
        1.0 if cand_type == "DATE" else 0.0,
        1.0 if cand_type == "NUMBER" else 0.0,
        1.0 if cand_type == "COUNTRY" else 0.0,
        1.0 if cand_type == "CAUSE" else 0.0,
        1.0 if cand_type == "TITLE" else 0.0,
        1.0 if (want in ("ANY", cand_type)) else 0.0,
        min(nt, 6) / 6.0,
        1.0 if nt == 1 else 0.0,
        1.0 if fc in ql else 0.0,                      # penalise restating the question
        1.0 if cand[:1].isupper() else 0.0,
        (sum(ch.isdigit() for ch in cand) / max(1.0, len(cand))),
        min(dist, 200) / 200.0,
        math.exp(-min(dist, 400) / 80.0),              # proximity kernel
        min(sent_rank, 30) / 30.0,
        1.0 if re.search(r"\b(sir|dame|king|queen|prince|princess|duke|"
                         r"count|countess|emperor|pope|saint|lord|lady|"
                         r"archduke|infanta)\b", sl[:120]) else 0.0,
        1.0 if re.search(r"\b(of|de|von|van|di|da|del)\b", fc) else 0.0,
        1.0 if re.search(r"\b(his|her|their)\s+\w+\s+" + re.escape(fc), sl) else 0.0,
    ]


N_SPAN_FEAT = 18


# --------------------------------------------------------------------------
# fitting
# --------------------------------------------------------------------------

def _candidate_sentences(rec, idx, rel, hop1, bridges, types, limit=60):
    """hop1 + type-compatible bridges + global BM25 top, in rank order."""
    ranked = idx.ranked()
    keep_titles = [hop1]
    want = RELATION_EXPECTED_TYPE.get(rel, "unknown")
    typed = [b for b in bridges if want == "unknown" or types.get(b) == want]
    keep_titles += (typed or bridges)[:4]
    picked: list[tuple[str, int, str]] = []
    seen = set()
    for _sc, t, sid, s in ranked:
        if t in keep_titles or len([p for p in picked if p[0] not in keep_titles]) < 8:
            key = (t, sid)
            if key in seen:
                continue
            seen.add(key)
            picked.append((t, sid, s))
        if len(picked) >= limit:
            break
    return picked, ranked


def fit_models(records: list[dict]) -> dict:
    sent_rows: list[tuple[list[float], int]] = []
    span_rows: list[tuple[list[float], int]] = []
    for g0 in records:
        rec = repair_context(g0)
        rel = relation_of(rec["question"])
        if rel in ("compare", "yesno"):
            continue
        idx = BM25Index(rec)
        idx._q = rec["question"]
        idx._ql = rec["question"].lower()
        hop1 = idx.hop1_title()
        bridges = idx.bridges(hop1)
        types = {t: entity_type(t, rec["context"]["sentences"][i])
                 for i, t in enumerate(rec["context"]["title"])}
        sfs_pairs = {(t, s) for t, s in zip(rec["supporting_facts"]["title"],
                                            rec["supporting_facts"]["sent_id"])}
        sfs_titles = {t for t, _ in sfs_pairs}
        cands, ranked = _candidate_sentences(rec, idx, rel, hop1, bridges, types)
        rank_of = {(t, sid): i for i, (t, sid, _) in enumerate(cands)}
        want = expected_class(rel)
        gold = str(g0["answers"][0])
        fg = fold(gold)
        for t, sid, s in cands:
            y = 1 if (t, sid) in sfs_pairs else 0
            sent_rows.append((sent_features(
                rec, t, sid, s, rel, hop1, bridges, rank_of[(t, sid)],
                idx.sent_score(s), types, idx.q_toks, set()), y))
            if y or re.search(r"\b" + re.escape(fg) + r"\b", fold(s)):
                for ct, cs in gen_spans(s, want):
                    fcs = fold(cs)
                    hit = (fcs == fg or bool(re.search(r"\b" + re.escape(fg) + r"\b", fcs))
                           or (len(fg) > 3 and bool(re.search(r"\b" + re.escape(fcs) + r"\b", fg))))
                    span_rows.append((span_features(
                        rec, rel, ct, cs, s, rank_of[(t, sid)], len(cands)), 1 if hit else 0))
    sent_model = Logistic(N_SENT_FEAT)
    sent_model.fit(sent_rows)
    span_model = Logistic(N_SPAN_FEAT)
    span_model.fit(span_rows)
    return {"sent": sent_model, "span": span_model,
            "stats": {"sent_rows": len(sent_rows), "span_rows": len(span_rows)}}


# --------------------------------------------------------------------------
# prediction
# --------------------------------------------------------------------------

def pick_sentence(rec, idx, rel, hop1, bridges, types, models, learned=True):
    cands, ranked = _candidate_sentences(rec, idx, rel, hop1, bridges, types)
    if not learned or models is None:
        return cands[0] if cands else ("", -1, "")
    rank_of = {(t, sid): i for i, (t, sid, _) in enumerate(cands)}
    best = None
    for t, sid, s in cands:
        x = sent_features(rec, t, sid, s, rel, hop1, bridges, rank_of[(t, sid)],
                          idx.sent_score(s), types, idx.q_toks, set())
        p = models["sent"].score(x)
        key = (-p, rank_of[(t, sid)])
        if best is None or key < best[0]:
            best = (key, (t, sid, s))
    return best[1] if best else ("", -1, "")


def pick_span(rec, rel, sentences, models, learned=True, topk=3):
    want = expected_class(rel)
    cands = []
    for r, (t, sid, s) in enumerate(sentences[:topk]):
        for ct, cs in gen_spans(s, want):
            cands.append((r, t, sid, s, ct, cs))
    if not cands:
        return ""
    if not learned or models is None:
        return cands[0][5]
    best = None
    for r, t, sid, s, ct, cs in cands:
        x = span_features(rec, rel, ct, cs, s, r, len(sentences))
        p = models["span"].score(x)
        key = (-p, len(cs))
        if best is None or key < best[0]:
            best = (key, cs, p)
    return best[1] if best else ""


def handler_fallback(rec, rel, idx, sentences):
    """Deterministic per-relation extractor (#6). Never returns empty when a
    primitive can produce something; the registry keeps each relation
    independent so one change cannot regress another."""
    sents = [s for _, _, s in sentences]
    target = _relation_target(rec, rel, idx)
    if target:
        sents = [s for t, _, s in idx.sents if t == target] + sents
    if rel == "cause":
        return B.best_cause_span(sents) or ""
    if rel in ("birthplace", "deathplace", "workplace"):
        vital = "born" if rel == "birthplace" else ("died" if rel == "deathplace" else "")
        got = B.scored_location_span(sents[:14], idx.q_toks, vital)
        return got or B.best_location_span(sents, idx.q_toks)
    if rel == "country":
        return B.best_country_span(sents)
    if rel == "award":
        return B.best_award_span(sents, idx.q_toks, set())
    if rel == "date":
        return B.best_date_span(sents)
    if rel == "number":
        return B.best_number_span(sents)
    return (B.cue_anchored_span(sents, idx.q_toks, set())
            or (B.name_spans(" ".join(sents), idx.q_toks, set()) or [""])[0])


def _relation_target(rec, rel, idx):
    q = rec["question"]
    hop1 = idx.hop1_title()
    t = B.resolve_relation_target(q, hop1, idx)
    if t:
        return t
    # #8 coref: "his/her <kin> X" in hop1 -> X is the next node
    kin = "|".join(TARGET_CUES.get(rel, KINSHIP_CUES)[:4])
    for s in (ss for tt, _, ss in idx.sents if tt == hop1):
        m = re.search(r"\b(?:his|her|their)\s+(?:" + kin + r")\s+" + CAP +
                      r"(?:\s+" + CAP + r"){0,4}", s)
        if m:
            name = re.sub(r"^(?:" + kin + r")\s+", "", m.group(0), flags=re.I)
            name = re.sub(r"^(?:his|her|their)\s+", "", name, flags=re.I)
            tt = B.match_title(name, idx)
            if tt and tt != hop1:
                return tt
    return ""


# --------------------------------------------------------------------------
# patch index: #2 BM25 + #5 entity-type gate on hop-2 candidates
# --------------------------------------------------------------------------

_USE_BM25 = True
_USE_TYPES = True


class PatchIndex(BM25Index):
    """BM25 scoring plus a type-compatible ordering of hop-2 candidates.

    Reordering only -- the candidate set is never emptied, so a wrong type
    guess degrades to the deterministic order instead of losing the hop.
    Each switch is honoured so the ideas can be ablated independently.
    """

    def sent_score(self, text: str, qtoks: set[str] | None = None) -> float:
        if not _USE_BM25:
            return _BASE_DOCINDEX.sent_score(self, text, qtoks)
        return super().sent_score(text, qtoks)

    def bridges(self, hop1: str, topk: int = 4) -> list[str]:  # type: ignore[override]
        base = _BASE_DOCINDEX.bridges(self, hop1, topk=topk)
        if not _USE_TYPES or not base:
            return base
        rel = relation_of(getattr(self, "_ql", "") or "")
        want = RELATION_EXPECTED_TYPE.get(rel, "unknown")
        if want == "unknown":
            return base
        types = {t: entity_type(t, self._para(t)) for t in self.titles}
        typed = [b for b in base if types.get(b) == want]
        return typed + [b for b in base if b not in typed]

    def _para(self, title: str) -> list[str]:
        try:
            return self.sentences[title]
        except (AttributeError, KeyError):
            pass
        return [s for t, _, s in self.sents if t == title]


_ORIG_PREDICT = B.predict
_ORIG_RESOLVE = B.resolve_relation_target
_ORIG_DOCINDEX = B.DocIndex
_BASE_DOCINDEX = B.DocIndex


def _coref_resolve(q: str, hop1: str, idx) -> str:
    """#8: deterministic target when a possessive kinship cue names an entity.

    'She was the daughter of his uncle Louis, Count of Evreux' -- the named
    span after the cue is the next node, regardless of whose uncle it is.
    """
    got = _ORIG_RESOLVE(q, hop1, idx)
    if got:
        return got
    rel = relation_of(q)
    kin = "|&".join([]) or "|".join(TARGET_CUES.get(rel, KINSHIP_CUES)[:5])
    for s in (ss for tt, _, ss in idx.sents if tt == hop1):
        m = re.search(r"\b(?:his|her|their)\s+(?:" + kin + r")\s+" + CAP +
                      r"(?:\s+" + CAP + r"){0,4}", s, re.I)
        if not m:
            continue
        name = m.group(0)
        name = re.sub(r"^(?:his|her|their)\s+", "", name, flags=re.I)
        name = re.sub(r"^(?:" + kin + r")\s+", "", name, flags=re.I)
        tt = B.match_title(name, idx)
        if tt and tt != hop1:
            return tt
    return ""


def install_patches(use_bm25: bool = True, use_types: bool = True,
                    use_coref: bool = True) -> None:
    global _USE_BM25, _USE_TYPES
    _USE_BM25, _USE_TYPES = use_bm25, use_types
    B.DocIndex = PatchIndex if (use_bm25 or use_types) else _ORIG_DOCINDEX
    B.resolve_relation_target = _coref_resolve if use_coref else _ORIG_RESOLVE


def restore_patches() -> None:
    B.DocIndex = _ORIG_DOCINDEX
    B.resolve_relation_target = _ORIG_RESOLVE


# --------------------------------------------------------------------------
# #3/#4: learned re-rank applied only when it is confident
# --------------------------------------------------------------------------

CONF_MIN = 0.80


def learned_answer(rec: dict, models: dict) -> tuple[str, float]:
    q = rec["question"]
    rel = relation_of(q)
    if rel in ("yesno", "compare") or models is None:
        return "", 0.0
    idx = PatchIndex(rec)
    idx._q = q
    idx._ql = q.lower()
    hop1 = idx.hop1_title()
    bridges = idx.bridges(hop1)
    types = {t: entity_type(t, rec["context"]["sentences"][i])
             for i, t in enumerate(rec["context"]["title"])}
    cands, _ = _candidate_sentences(rec, idx, rel, hop1, bridges, types)
    if not cands:
        return "", 0.0
    rank_of = {(t, sid): i for i, (t, sid, _) in enumerate(cands)}
    best = None
    for t, sid, s in cands:
        x = sent_features(rec, t, sid, s, rel, hop1, bridges, rank_of[(t, sid)],
                          idx.sent_score(s), types, idx.q_toks, set())
        p = models["sent"].score(x)
        if best is None or p > best[0]:
            best = (p, (t, sid, s))
    p_sent, top = best
    span = pick_span(rec, rel, [top], models, True, topk=1)
    if not span:
        return "", 0.0
    return B.clean_answer(span), p_sent


# --------------------------------------------------------------------------
# #9 corpus index (open-book protocol variant, opt-in)
# --------------------------------------------------------------------------

CORPUS: dict[str, list[str]] | None = None
CORPUS_BY_TOK: dict[str, list[str]] = {}


def build_corpus(rows: list[dict]) -> dict[str, list[str]]:
    """Title -> sentences over the union of every provided context.

    This is the dataset's own retrieval corpus reconstructed from the eval
    file, so using it is an *open-book* protocol change, not a free win.
    """
    corpus: dict[str, list[str]] = {}
    for g in rows:
        for t, ss in zip(g["context"]["title"], g["context"]["sentences"]):
            corpus.setdefault(t, list(ss))
    CORPUS_BY_TOK.clear()
    for t in corpus:
        for w in set(content_tokens(t)):
            CORPUS_BY_TOK.setdefault(w, []).append(t)
    return corpus


def augment_with_corpus(rec: dict, limit: int = 2) -> dict:
    """Append corpus paragraphs named by hop-1 but absent from the context.

    Only titles the hop-1 lead actually mentions are pulled in, so this
    approximates a retrieval step rather than dumping the corpus.
    """
    if CORPUS is None or not CORPUS:
        return rec
    ctx = rec["context"]
    present = set(ctx["title"])
    idx = BM25Index(rec)
    idx._q = rec["question"]
    idx._ql = rec["question"].lower()
    hop1 = idx.hop1_title()
    blob = fold(" ".join(s for t, _, s in idx.sents if t == hop1))
    # only titles sharing a distinctive token with the hop-1 lead are checked
    candidates: list[str] = []
    seen_c: set[str] = set()
    for w in set(content_tokens(blob)):
        for t in CORPUS_BY_TOK.get(w, ()):
            if t not in seen_c:
                seen_c.add(t)
                candidates.append(t)
    candidates.sort(key=lambda t: -len(t))
    extra: list[str] = []
    for t in candidates:
        if t in present or len(extra) >= limit:
            continue
        if len(t) < 4:
            continue
        if fold(t) in blob:
            extra.append(t)
    if not extra:
        return rec
    g = dict(rec)
    g["context"] = {"title": list(ctx["title"]) + extra,
                    "sentences": list(ctx["sentences"]) + [CORPUS[t] for t in extra]}
    return g


def predict_v2(g0: dict, models=None, learned=True) -> str:
    """Baseline answer, overridden only by a confident learned re-rank."""
    rec = repair_context(g0)
    if CORPUS:
        rec = augment_with_corpus(rec)
    base = B.clean_answer(_ORIG_PREDICT(rec)[0])
    if not learned or models is None:
        return base
    cand, conf = learned_answer(rec, models)
    if cand and conf >= CONF_MIN and norm(cand) != norm(base):
        return cand
    return base


# --------------------------------------------------------------------------
# cross-fitted evaluation
# --------------------------------------------------------------------------

def fold_of(rid: str) -> int:
    return int(md5(rid.encode()).hexdigest(), 16) % 2


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--gold", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--learned", action="store_true",
                    help="enable #3/#4 (measured negative: full-set 0.3912, off by default)")
    ap.add_argument("--no-repair", action="store_true", help="disable #1")
    ap.add_argument("--no-bm25", action="store_true", help="disable #2")
    ap.add_argument("--no-types", action="store_true", help="disable #5")
    ap.add_argument("--no-coref", action="store_true", help="disable #8")
    ap.add_argument("--corpus-index", action="store_true",
                    help="#9 open-book variant (protocol change, measured apart)")
    ap.add_argument("--limit", type=int, default=0)
    args = ap.parse_args()

    rows = [json.loads(l) for l in open(args.gold, encoding="utf-8")]
    if args.limit:
        rows = rows[: args.limit]
    outdir = Path(args.out)
    outdir.mkdir(parents=True, exist_ok=True)

    global repair_context, CORPUS
    if args.no_repair:
        repair_context = lambda g: g  # type: ignore[assignment]
    install_patches(not args.no_bm25, not args.no_types, not args.no_coref)
    if args.corpus_index:
        CORPUS = build_corpus(rows)
        print(f"corpus: {len(CORPUS)} titles (open-book protocol variant)", flush=True)

    learned = args.learned
    preds: dict[str, str] = {}
    for f in (0, 1):
        test_rows = [r for r in rows if fold_of(r["id"]) == f]
        train_rows = [r for r in rows if fold_of(r["id"]) != f]
        models = fit_models(train_rows) if learned else None
        if learned:
            print(f"fold {f}: train {len(train_rows)} ({models['stats']}) "
                  f"test {len(test_rows)}", flush=True)
        for r in test_rows:
            preds[r["id"]] = predict_v2(r, models, learned)
        del models

    restore_patches()

    gold = {r["id"]: r for r in rows}
    em = f1 = 0.0
    with open(outdir / "pred.jsonl", "w", encoding="utf-8") as fh:
        for r in rows:
            p = preds.get(r["id"], "")
            fh.write(json.dumps({"id": r["id"], "answers": [p]},
                                ensure_ascii=False) + "\n")
            g = str(gold[r["id"]]["answers"][0])
            em += 1 if norm(g) == norm(p) else 0
            f1 += B.token_f1(g, p)
    n = max(1, len(rows))
    metrics = {"records": len(rows), "em": em / n, "em_count": int(em),
               "f1": f1 / n, "learned": learned,
               "repair": not args.no_repair, "bm25": not args.no_bm25,
               "types": not args.no_types, "coref": not args.no_coref,
               "corpus_index": bool(args.corpus_index)}
    (outdir / "metrics.json").write_text(json.dumps(metrics, indent=2) + "\n")
    print(json.dumps(metrics))


if __name__ == "__main__":
    main()
