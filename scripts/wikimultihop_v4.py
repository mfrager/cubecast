#!/usr/bin/env python3
"""2WikiMultiHopQA v3: deterministic, no LLM. Five new solution groups on top of baseline.

Groups F/G/H (flags allow ablation; all on by default):
  F granularity -- expand pred to verbatim longer span in pool
                  ('Naha' -> 'Naha, Okinawa'; 'Yi Kang' -> 'Prince Yi Kang'),
                  strip bare trailing ordinals ("Berthier, 1st" -> head),
                  truncate comma-merged double names
                  ('Rukn al-Dawla Fanna Khusraw' -> 'Rukn al-Dawla').
  G clause+nat -- where born/died: search only the clause holding the
                  vital word (exile/service clauses excluded); nationality /
                  country questions read the target paragraph only.
  H kinship2  -- gender-aware TWO_PARENT pick (grandmother -> female side)
                  with spouse-sentence exclusion, for grandfather /
                  grandmother / in-law questions.

Legacy v3 groups (flags allow ablation; all on by default):
  A canonical  -- full-date upgrade (bare year -> full date in same sentence),
                  person-suffix strip ("X and Y" -> X, "X of Spoonhill" -> X
                  for who-questions), institution expansion (single-token
                  prefix -> full multi-token span in same sentence).
  B where      -- died-place regex ("died Coswig, 19 Jan 1405" -> Coswig),
                  battle scoping (where-died + "Battle of X" -> X),
                  last-place carryover (death sentence without place takes
                  the last in/at <Place> of the previous 2 sentences).
  C scope      -- hop-2 paragraph scoping: when an explicit relation target
                  resolves (director/father/manufacturer/founder...), span
                  search leads with the target paragraph, then hop1.
  D kinship    -- blood vs spouse separation: "married X, daughter of Y"
                  populates spouse subtree only; spouse/sibling extraction
                  ("wife, Catherine", "his younger brother Isaac II").
  E founder    -- founded/manufactured-by agent ("founded in 1866 by Henri
                  Nestle" -> person after by, not the org before it).

Base also includes v2 #1 (repair) + #2 (BM25), no learned models.
"""
from __future__ import annotations
import argparse, json, math, re
from hashlib import md5
from pathlib import Path
import sys
sys.path.insert(0, str(Path(__file__).resolve().parent))
import wikimultihop_baseline as B

norm = B.normalize_answer

# ---- toggles ----
USE_CANON = True
USE_WHERE = False
USE_SCOPE = True
USE_KIN = True
USE_FOUNDER = False
USE_GRAN = True
USE_CLAUSE = True
USE_KIN2 = True

# ---- A0 repair (from v2) ----
ARTIFACT_SUBS = (
    (re.compile(r"(\w)\(\s"), r"\1 ("),
    (re.compile(r"\(\s+"), "("),
    (re.compile(r"\(\s*\)"), ""),
    (re.compile(r"\s+([,.;:])"), r"\1"),
)
TERMINAL = re.compile(r"[.!?][\"\u201d\u2019]?\s*$")

def repair_sentences(sents):
    out, buf = [], ""
    for s in sents:
        s = s.strip()
        if not s: continue
        buf = f"{buf} {s}".strip() if buf else s
        opens = buf.count("(") - buf.count(")")
        if TERMINAL.search(buf) and opens <= 0:
            out.append(buf); buf = ""
    if buf: out.append(buf)
    rep = []
    for s in out:
        for pat, r in ARTIFACT_SUBS: s = pat.sub(r, s)
        rep.append(re.sub(r"\s+", " ", s).strip())
    return rep or [""]

def repair_context(gold):
    ctx = gold["context"]
    g = dict(gold)
    g["context"] = {"title": list(ctx["title"]),
        "sentences": [repair_sentences(list(ss)) for ss in ctx["sentences"]]}
    return g

# ---- B0 BM25 (from v2) ----
class BM25Index(B.DocIndex):
    K1 = 1.2; BB = 0.75
    def __init__(self, gold):
        super().__init__(gold)
        lens = [len(B.content_tokens(s)) for _, _, s in self.sents]
        self.avgdl = max(1.0, sum(lens) / max(1, len(lens)))
        self.slen = {(t, sid): len(B.content_tokens(s)) for t, sid, s in self.sents}
        self.tf = {}
        for t, sid, s in self.sents:
            for w in B.content_tokens(s):
                self.tf.setdefault(w, {}).setdefault((t, sid), 0)
                self.tf[w][(t, sid)] += 1
        self.n = max(1, len(self.sents))
        self.df = {w: len(d) for w, d in self.tf.items()}
    def sent_score(self, text, qtoks=None):
        key = None
        for t, sid, s in self.sents:
            if s is text or s == text: key = (t, sid); break
        if key is None: return super().sent_score(qtoks)
        qt = self.q_toks if qtoks is None else qtoks
        dl = self.slen.get(key, 1)
        tot = 0.0
        for w in qt:
            f = self.tf.get(w, {}).get(key, 0)
            if not f: continue
            df = self.df.get(w, 0)
            idf = math.log(1 + (self.n - df + 0.5) / (df + 0.5))
            tot += idf * (f * (self.K1 + 1)) / (f + self.K1 * (1 - self.BB + self.BB * dl / self.avgdl))
        return tot

_ORIG_DOCINDEX = B.DocIndex
B.DocIndex = BM25Index
_ORIG_RESOLVE = B.resolve_relation_target


def _norm_exact(s):
    # punctuation-insensitive: 'ernest i,' == 'ernest i'; parens dropped
    s = B.fold(s)
    s = re.sub(r"\s*\(.*?\)", " ", s)
    s = re.sub(r"[^a-z0-9' ]+", " ", s)
    return re.sub(r"\s+", " ", s).strip()


def _exact_match_title(name, idx):
    """Exact-title match only: mention must equal a title (or its
    paren-stripped / lead-token variant) after punctuation folding.

    Fuzzy substring/first-name matching (score >= 0.7) is what sends scope
    to same-surname distractors (Anhalt princes, Ferrers earls), so scope
    now requires a punctuation-insensitive exact hit and otherwise returns
    '' (no scoping)."""
    n = _norm_exact(name)
    if len(n) < 3:
        return ""
    for t in idx.titles:
        if _norm_exact(t) == n:
            return t
        no_paren = re.sub(r"\s*\(.*?\)", "", t).strip()
        if _norm_exact(no_paren) == n:
            return t
        for v in B.DocIndex.title_variants(t):
            if _norm_exact(v) == n:
                return t
    return ""


def _mutual_link(hop1, target, idx) -> bool:
    """Hop2 paragraph names hop1 back (any title variant). Same-surname
    distractors (other Anhalt princes) fail this; true parents/children
    usually pass."""
    text = B.fold(" ".join(s for t, _, s in idx.sents if t == target))
    return any(B.fold(v) in text for v in B.DocIndex.title_variants(hop1))


def _exact_resolve_relation_target(q, hop1, idx):
    """Same cues as baseline, tiered: exact-title hit wins; otherwise a
    fuzzy hit is accepted only with a mutual back-link (hop2 names hop1).
    Without either, return '' (no scoping) instead of a same-surname
    distractor."""
    para = " ".join(s for t, _, s in idx.sents if t == hop1)
    if not para:
        return ""
    fuzzy_fallback = ""
    for qpat, cues in B.RELATION_TARGET_CUES:
        if not qpat.search(q):
            continue
        for cue in cues:
            m = re.search(cue, para, re.UNICODE)
            if not m:
                continue
            name = m.group(1).strip().strip(",.")
            name = re.split(r"\s+(?:and|starring|who|which|with)\s+", name)[0]
            target = _exact_match_title(name, idx)
            if target and target != hop1:
                return target
            if not fuzzy_fallback:
                ft = B.match_title(name, idx)
                if ft and ft != hop1:
                    fuzzy_fallback = ft
    kin = re.search(
        r"\b(father|mother|wife|husband|son|daughter|parent|sister|brother)\b", q, re.I)
    if kin:
        banned = {hop1.lower()}
        for s in (ss for t, _, ss in idx.sents if t == hop1):
            for m in B.CUE_RE.finditer(s):
                for span in B.name_spans(s[m.end():], idx.q_toks, banned):
                    target = _exact_match_title(span, idx)
                    if target and target != hop1:
                        return target
                    if not fuzzy_fallback:
                        ft = B.match_title(span, idx)
                        if ft and ft != hop1:
                            fuzzy_fallback = ft
    if fuzzy_fallback and _mutual_link(hop1, fuzzy_fallback, idx):
        return fuzzy_fallback
    return ""


B.resolve_relation_target = _exact_resolve_relation_target

NAME_RUN = B.NAME_RUN
CAP = r"[A-Z][\w'\u2019.-]*"

DIED_PLACE_RE = re.compile(
    r"\bdied\s+(?:in\s+|at\s+)?([A-Z][\w.'-]*(?:\s+[A-Z][\w.'-]*){0,3}),\s*"
    r"(?:\d{1,2}\s+[A-Za-z]+\s+\d{3,4}|[A-Za-z]+\s+\d{1,2},?\s+\d{3,4}|\d{3,4})")
BATTLE_RE = re.compile(r"\b[Bb]attle of ([A-Z][\w.'-]*(?:\s+[A-Z][\w.'-]*){0,2})")
IN_AT_PLACE_RE = re.compile(r"\b(?:in|at|near)\s+(?:the\s+|a\s+)?([A-Z][\w.'-]*(?:\s+[A-Z][\w.'-]*){0,3})")
FOUNDED_BY_RE = re.compile(r"founded(?:\s+in\s+\d{3,4})?\s+by\s+(" + NAME_RUN + r")")
FORMED_BY_RE = re.compile(r"(?:formed|established|created)(?:\s+in\s+\d{3,4})?\s+by\s+(?:the\s+merger\s+of\s+)?", re.I)
WIFE_RE = re.compile(r"(?:wife|husband)\s*,?\s+(" + NAME_RUN + r")", re.I)
POSS_WIFE_RE = re.compile(r"\b(?:his|her)\s+(?:wife|husband)\s*,?\s+(" + NAME_RUN + r")", re.I)
APOS_WIFE_RE = re.compile(r"'s\s+(?:wife|husband)\s*,?\s+(" + NAME_RUN + r")", re.I)
SIBLING_RE = re.compile(r"\b(?:his|her|their)\s+(?:younger|elder|eldest|older)\s+(?:brother|sister)\s+(" + NAME_RUN + r")", re.I)
BROTHER_OF_RE = re.compile(r"\bbrother\s+(" + NAME_RUN + r")", re.I)
MARRIED_DAUGHTER_RE = re.compile(r"\bmarried\s+(" + NAME_RUN + r")\s*,\s*daughter of\s+(" + NAME_RUN + r")", re.I)
FULL_DATE_IN_SENT_RE = B.DATE_RE

def _sents_of(idx, title):
    return [s for t, _, s in idx.sents if t == title]

def canonicalize(pred, pool_sents, question):
    """Group A: date upgrade, person-suffix strip, institution expansion."""
    if not USE_CANON: return pred
    ql = question.lower()
    # 1. bare-year -> full date in same sentence
    if re.fullmatch(r"\s*(1[0-9]{3}|20[0-9]{2})\s*", pred or ""):
        yr = pred.strip()
        for s in pool_sents:
            for m in FULL_DATE_IN_SENT_RE.finditer(s):
                span = m.group(1).strip()
                if yr in span and re.search(r"[A-Za-z]", span):
                    return span
    p = (pred or "").strip()
    # 2. person "X and Y" -> X for who-questions (paternal grandfather cases)
    if re.match(r"^(who|whose)\b", ql) and " and " in p:
        head = p.split(" and ")[0].strip()
        if len(head) >= 3:
            # keep titles: "John de Vere, 15th Earl of Oxford and Elizabeth" -> "John de Vere, 15th Earl of Oxford"
            p = head
    # 3. strip trailing " of <Place>" only when safe: Baronet designations
    # ("1st Baronet of Spoonhill" -> gold drops it) or a doubled "of"
    # ("2nd Earl of Gosford of Gosford Castle" -> drop the last). A single
    # "Earl/Count/Duke of X" is kept ("2nd Earl of Derby" is the gold).
    if re.match(r"^(who|whose)\b", ql):
        m2 = re.match(r"^(.*(?:Earl|Count|Duke|Marquess|Baron) of [A-Z][\w.'-]*)\s+of\s+[A-Z].*$", p)
        if m2: p = m2.group(1).strip()
        elif re.search(r",\s*\d+(st|nd|rd|th)\s+Baronet\s+of\s+[A-Z]", p):
            m = re.match(r"^(.*,\s*\d+(?:st|nd|rd|th)\s+Baronet)\s+of\s+[A-Z].*$", p)
            if m: p = m.group(1).strip()
    # 4. single-token prefix -> expand to full span in sentence (Christ -> Christ Church)
    if re.fullmatch(r"[A-Z][\w.'-]+", p or "") and len(p) > 2:
        for s in pool_sents:
            m = re.search(r"\b" + re.escape(p) + r"\s+([A-Z][\w.'-]*(?:\s+[A-Z][\w.'-]*){0,2})", s)
            if m:
                full = (p + " " + m.group(1)).strip()
                # only expand for institution/school words or multiword names present verbatim
                if re.search(r"\b(Church|College|University|School|Academy|Hall|Chapel|House)\b", full):
                    return full
    return p

def where_fixes(question, pool_sents, base):
    """Group B. Returns improved place or ''."""
    if not USE_WHERE: return ""
    ql = question.lower()
    is_death = ("died" in ql or "death" in ql or "die " in ql)
    # died <Place>, <date>
    for s in pool_sents[:6]:
        m = DIED_PLACE_RE.search(s)
        if m:
            place = B.clean_place_span(m.group(1))
            if place and not re.fullmatch(r"(I|II|III|IV|V)", place):
                return place
    # battle scoping for where-died
    if is_death:
        for s in pool_sents[:6]:
            m = BATTLE_RE.search(s)
            if m:
                town = B.clean_place_span(m.group(1))
                if town: return town
    # last-place carryover: death sentence without place
    if is_death and base:
        # if base looks like an event ("Second Barons' War") prefer carryover
        for i, s in enumerate(pool_sents[:6]):
            sl = s.lower()
            if any(w in sl for w in ("died", "death", "killed", "massacre", "victim")) and not IN_AT_PLACE_RE.search(s):
                # look back up to 2 sentences
                for j in range(max(0, i - 2), i):
                    mm = list(IN_AT_PLACE_RE.finditer(pool_sents[j]))
                    if mm:
                        cand = B.clean_place_span(mm[-1].group(1))
                        if cand and cand.lower() not in ("the", "a"):
                            return cand
    return ""

def kinship_fixes(question, pool_sents, idx, hop1):
    """Group D. Spouse / sibling direct extraction (who-questions only)."""
    if not USE_KIN: return ""
    ql = question.lower()
    first = (ql.strip().split() or [''])[0]
    if first in ("where", "when", "which", "what") and ("born" in ql or "country" in ql or "from" in ql or "place" in ql):
        return ""
    if first not in ("who", "whose"):
        return ""
    if any(k in ql for k in ("spouse", "wife", "husband", "stepmother", "stepfather")):
        for s in pool_sents[:8]:
            for rx in (POSS_WIFE_RE, APOS_WIFE_RE, WIFE_RE):
                m = rx.search(s)
                if m:
                    for span in B.name_spans(m.group(1), idx.q_toks, {hop1.lower()}):
                        return span
    if "sibling" in ql or "brother" in ql or "sister" in ql:
        for s in pool_sents[:8]:
            m = SIBLING_RE.search(s)
            if m:
                for span in B.name_spans(m.group(1), idx.q_toks, {hop1.lower()}):
                    return span
            # "deposing, blinding ... his younger brother Isaac II" pattern w/o younger? fallback
            if "brother" in s.lower() or "sister" in s.lower():
                m2 = re.search(r"\bhis\s+(?:brother|sister)\s+(" + NAME_RUN + r")", s, re.I)
                if m2:
                    for span in B.name_spans(m2.group(1), idx.q_toks, {hop1.lower()}):
                        return span
    return ""

def founder_fix(question, pool_sents, idx, hop1):
    """Group E."""
    if not USE_FOUNDER: return ""
    if "founder" not in question.lower() and "founded" not in question.lower():
        return ""
    for s in pool_sents:
        m = FOUNDED_BY_RE.search(s)
        if m:
            for span in B.name_spans(m.group(1), idx.q_toks, {hop1.lower()}):
                # must look like a person (2+ tokens or with initial), not org
                if len(span.split()) >= 2:
                    return span
    return ""

TITLE_WORDS = ("Prince", "Princess", "King", "Queen", "Emperor", "Empress",
               "Sir", "Dame", "Lady", "Lord", "Dr", "Pandit", "Saint", "St")
BARE_ORD_RE = re.compile(r",\s*\d+(?:st|nd|rd|th)$")


def gran_fix(pred, pool_sents, question):
    """Group F. Expansion to verbatim longer spans + safe truncations."""
    if not USE_GRAN:
        return pred
    p = (pred or "").strip()
    if not p:
        return p
    # bare ordinal: 'Louis-Alexandre Berthier, 1st' -> head
    if BARE_ORD_RE.search(p):
        return BARE_ORD_RE.sub("", p).strip()
    # comma-merged double name (who-questions only): 'Rukn al-Dawla Fanna
    # Khusraw' where the sentence reads 'son of Rukn al-Dawla, Fanna
    # Khusraw' -> head. Gated: the same pattern truncates award/film
    # answers ('Sangeet Natak Akademi Award' -> head) which gold keeps.
    first_q = (question.strip().split() or [""])[0].lower()
    if first_q not in ("who", "whose"):
        # still allow bare-ordinal strip above; skip merge/title rules
        return p
    if "," not in p and len(p.split()) >= 3:
        for s in pool_sents:
            for k in range(3, 1, -1):
                head = " ".join(p.split()[:k])
                if head + "," in s:
                    # only truncate when the comma-rest is a bare second name
                    # ('Rukn al-Dawla, Fanna Khusraw' -> head). When it is a
                    # title appositive ('William VIII, Lord of Montpellier')
                    # the rest belongs to the answer -> keep.
                    rest = s.split(head + ",", 1)[1]
                    m2 = re.match(r"\s*([A-Z][\w.'-]*(?:\s+[A-Z][\w.'-]+){0,4})", rest)
                    if m2 and not re.search(r"\b(Lord|Lady|Sir|Dame|Prince|Princess|King|Queen|Earl|Count|Duke|Baron|Sr|Jr|II|III|IV|V|of|the)\b", m2.group(1)):
                        return head.strip()
    # place expansion DISABLED (measured -4 on sample100): gold is
    # city-only as often as City,State ('Xi'an' vs 'Xi'an, Shaanxi';
    # 'Liverpool' vs 'Liverpool, Lennon' false positive), so blind
    # expansion loses. Kept off pending a gold-convention rule.
    # title expansion DISABLED (measured negative): gold drops Sir/Dame
    # as often as it keeps Prince/Princess, and sentence titles do not
    # predict which ('Sir Charles Wheatstone' vs gold 'Charles Wheatstone').
    return p


def clause_where(question, pool_sents, target_sents=None):
    """Group G1. Search only the clause holding the vital word, restricted
    to the target paragraph when it resolves (distractor clauses like
    'South Porcupine, Ontario' otherwise win)."""
    if not USE_CLAUSE:
        return ""
    ql = question.lower()
    vital = "died" if ("died" in ql or "death" in ql or "die " in ql) else ("born" if ("born" in ql or "birth" in ql) else "")
    if not vital:
        return ""
    want = "died" if vital == "died" else "born"
    search = list(target_sents)[:6] if target_sents else pool_sents[:6]
    # country names / demonyms are (almost) never where-born/died golds;
    # institution words and 2-letter codes ('UK') are extraction noise.
    skip_toks = set(B.tok(" ".join(B.COUNTRY_NAMES))) | {"university", "school", "college", "hospital", "station", "academy", "uk", "us", "eu"}
    for s in search:
        sl = s.lower()
        if want not in sl and ("death" not in sl and "birth" not in sl):
            continue
        # split into clauses; keep the one(s) with the vital word. Never
        # split on commas: 'born in New Orleans, Louisiana' is one span
        # (splitting turns gold 'New Orleans, Louisiana' into 'New Orleans').
        clauses = re.split(r"[;]|\s+\b(?:and|while|after|before|when|where|who|which)\b\s+", s)
        vit_clauses = [c for c in clauses if want in c.lower() or ("death" in c.lower() if vital == "died" else "birth" in c.lower())]
        for c in vit_clauses or [s]:
            for m in B.LOC_PREP_RE.finditer(c):
                span = B.clean_place_span(m.group(1))
                if span and span.lower() not in ("the", "a"):
                    if re.fullmatch(r"(I|II|III|IV|V|VI|VII|VIII|IX|X)", span):
                        continue
                    toks = set(B.tok(span))
                    if not toks or toks <= set(B.tok(question)):
                        continue
                    if len(span) <= 3:
                        continue
                    if toks & skip_toks:
                        continue
                    return span
    return ""


def nat_fix(question, idx, target):
    """Group G2. Nationality/country reads the target paragraph only."""
    if not USE_CLAUSE:
        return ""
    ql = question.lower()
    if not ("nationality" in ql or "country" in ql or "is from" in ql):
        return ""
    # never hijack yes/no or 'A or B' comparisons (their answers are
    # yes/no/a title, not a country)
    first = (ql.strip().split() or [""])[0]
    if first in B.AUX_YN or " or " in ql:
        return ""
    sub = [s for t, _, s in idx.sents if t == target] if target else []
    if not sub:
        return ""
    got = B.best_country_span(sub)
    return got or ""


FEM_CUES = ("she", "her", "daughter", "wife", "mother", "sister", "queen",
            "princess", "lady", "actress", "empress", "countess", "duchess")
MASC_CUES = ("he", "his", "son", "husband", "father", "brother", "king",
             "prince", "lord", "actor", "emperor", "count", "duke")


def gender_of(title, idx) -> str:
    blob = B.fold(" ".join(s for t, _, s in idx.sents if t == title)).lower()
    f = sum(1 for w in FEM_CUES if w in blob)
    m = sum(1 for w in MASC_CUES if w in blob)
    # title-word tiebreak
    tl = title.lower()
    if any(w in tl for w in ("princess", "queen", "empress", "countess", "lady", "duchess")):
        f += 3
    if any(w in tl for w in ("prince", "king", "emperor", "lord", "duke")) and "princess" not in tl:
        m += 3
    if f == m:
        return ""
    return "F" if f > m else "M"


def parents_of(title, idx):
    """[(name, resolved_title_or_'', gender)] excluding spouse sentences."""
    out = []
    seen = set()
    for s in (ss for t, _, ss in idx.sents if t == title):
        sl = s.lower()
        if any(w in sl for w in ("married", "wife", "husband", "wedding")):
            continue
        for m in B.TWO_PARENT_RE.finditer(s):
            for grp in (m.group(1), m.group(2)):
                for span in B.name_spans(grp, idx.q_toks, {title.lower()}):
                    if span.lower() in seen:
                        continue
                    seen.add(span.lower())
                    tt = _exact_match_title(span, idx) or B.match_title(span, idx)
                    g = gender_of(tt, idx) if tt else ("F" if any(w in grp.lower() for w in ("actress", "queen", "princess", "duchess", "countess", "lady", "wife", "daughter", "mother", "she", "her")) else ("M" if any(w in grp.lower() for w in ("actor", "king", "prince", "duke", "count", "lord", "husband", "son", "father", "he", "his")) else ""))
                    out.append((span, tt, g))
            if out:
                return out
    # single-parent fallback (non-spouse sentences only)
    for s in (ss for t, _, ss in idx.sents if t == title):
        if any(w in s.lower() for w in ("married", "wife", "husband")):
            continue
        for m in B.CUE_RE.finditer(s):
            for span in B.name_spans(s[m.end():], idx.q_toks, {title.lower()}):
                if span.lower() in seen:
                    continue
                seen.add(span.lower())
                tt = _exact_match_title(span, idx) or B.match_title(span, idx)
                g = gender_of(tt, idx) if tt else ""
                out.append((span, tt, g))
                if len(out) >= 2:
                    return out
    return out


def kinship2_fix(question, idx, hop1):
    """Group H. Gender-aware grandparent / in-law chains."""
    if not USE_KIN2:
        return ""
    ql = question.lower()
    want_gp = ("grandfather" in ql or "grandmother" in ql)
    want_il = ("in-law" in ql or "mother-in-law" in ql or "father-in-law" in ql)
    if not (want_gp or want_il):
        return ""
    want_female = ("grandmother" in ql or "mother-in-law" in ql)
    # in-law: spouse's parent of wanted gender
    if want_il:
        spouse = B.resolve_spouse(hop1, idx)
        if not spouse:
            for s in (ss for t, _, ss in idx.sents if t == hop1):
                for rx in (POSS_WIFE_RE, APOS_WIFE_RE, WIFE_RE):
                    m = rx.search(s)
                    if m:
                        for span in B.name_spans(m.group(1), idx.q_toks, {hop1.lower()}):
                            spouse = _exact_match_title(span, idx) or B.match_title(span, idx) or spouse
                            break
        if not spouse:
            return ""
        for _name, tt, g in parents_of(spouse, idx):
            if (want_female and g == "F") or (not want_female and g == "M"):
                return _name
        ps = parents_of(spouse, idx)
        # fallback: second parent for mother / first for father (common order)
        if ps:
            return ps[1][0] if (want_female and len(ps) > 1) else ps[0][0]
        return ""
    # grandparent: line-aware two-step
    maternal = "maternal" in ql
    # step 1: the middle parent (father for paternal, mother for maternal;
    # default: grandfather->male line, grandmother->female line)
    mid_want_female = maternal or ("grandmother" in ql and not maternal and "paternal" not in ql)
    if "paternal" in ql:
        mid_want_female = False
    mid = ""
    for name, tt, g in parents_of(hop1, idx):
        if (mid_want_female and g == "F") or ((not mid_want_female) and g == "M"):
            mid, mid_tt = name, tt
            break
    if not mid:
        ps = parents_of(hop1, idx)
        if not ps:
            return ""
        # positional fallback: grandmother->2nd, grandfather->1st
        pick = 1 if ("grandmother" in ql and len(ps) > 1) else 0
        mid, mid_tt = ps[pick][0], ps[pick][1]
    # step 2: the grandparent of wanted gender from the middle parent
    scope_title = mid_tt or hop1
    cands = parents_of(scope_title, idx) if scope_title != hop1 else []
    for name, _tt, g in cands:
        if (want_female and g == "F") or ((not want_female) and g == "M"):
            return name
    if cands:
        pick = 1 if (want_female and len(cands) > 1) else 0
        return cands[pick][0]
    return ""


def predict_v3(g0):
    rec = repair_context(g0)
    idx = B.DocIndex(rec)
    q = rec["question"]; ql = q.lower()
    idx._q = q; idx._ql = ql
    hop1 = idx.hop1_title()
    bridges = idx.bridges(hop1)
    target = _exact_resolve_relation_target(q, hop1, idx)
    # Group C scoping: target paragraph leads, then hop1, then traversal pool
    if USE_SCOPE and target:
        # temporarily boost: build pool with target first
        target_sents = _sents_of(idx, target)
        hop1_sents = _sents_of(idx, hop1)
        scoped_pool = target_sents + hop1_sents
    else:
        scoped_pool = []
    # base answer from shipped pipeline on repaired context (BM25 via patched DocIndex)
    base = B.clean_answer(B.predict(rec)[0])
    # candidate pools for fixes
    if scoped_pool:
        pool = scoped_pool
    else:
        ranked = idx.ranked()
        hop2 = [r for r in idx.ranked(idx.residual_tokens(hop1)) if r[1] in bridges]
        pool = [s for _, _, _, s in hop2[:3]] + [s for _, _, _, s in ranked[:6]]
        # dedupe
        seen = set(); up = []
        for s in pool:
            if s not in seen: seen.add(s); up.append(s)
        pool = up[:8]
    # H kinship2 chain (grandfather/grandmother/in-law) overrides base
    got = kinship2_fix(q, idx, hop1)
    if got: return B.clean_answer(gran_fix(canonicalize(got, pool, q), pool, q))
    # G2 nationality restricted to target paragraph
    got = nat_fix(q, idx, target)
    if got: return B.clean_answer(gran_fix(canonicalize(got, pool, q), pool, q))
    # G1 clause-scoped where born/died (target-restricted; override only)
    if q.strip().split()[0].lower() == "where":
        got = clause_where(q, pool, _sents_of(idx, target) if target else [])
        if got and B.normalize_answer(got) != B.normalize_answer(base):
            # override only when base is not in the target paragraph (base
            # already right from the right paragraph -> keep it). A comma
            # base ('Bakersfield, California') is high-precision: keep it.
            if "," in (base or ""):
                pass
            else:
                tblob = B.fold(" ".join(_sents_of(idx, target))) if target else ""
                if not target or B.fold(base) not in tblob:
                    return B.clean_answer(gran_fix(canonicalize(got, pool, q), pool, q))
    # E founder first (deterministic, high precision)
    got = founder_fix(q, pool, idx, hop1)
    if got: return B.clean_answer(gran_fix(canonicalize(got, pool, q), pool, q))
    # D kinship
    got = kinship_fixes(q, pool, idx, hop1)
    if got: return B.clean_answer(gran_fix(canonicalize(got, pool, q), pool, q))
    # B where (legacy, off by default)
    if q.strip().split()[0].lower() == "where":
        got = where_fixes(q, pool, base)
        if got: return B.clean_answer(gran_fix(canonicalize(got, pool, q), pool, q))
    return B.clean_answer(gran_fix(canonicalize(base, pool, q), pool, q))

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--gold", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--limit", type=int, default=0)
    ap.add_argument("--no-canonical", action="store_true")
    ap.add_argument("--no-where", action="store_true")
    ap.add_argument("--no-scope", action="store_true")
    ap.add_argument("--no-kinship", action="store_true")
    ap.add_argument("--no-founder", action="store_true")
    ap.add_argument("--no-gran", action="store_true")
    ap.add_argument("--no-clause", action="store_true")
    ap.add_argument("--no-kin2", action="store_true")
    args = ap.parse_args()
    global USE_CANON, USE_WHERE, USE_SCOPE, USE_KIN, USE_FOUNDER
    global USE_GRAN, USE_CLAUSE, USE_KIN2
    USE_CANON = not args.no_canonical
    USE_WHERE = False  # legacy B measured negative; kept off (flag ignored)
    USE_SCOPE = not args.no_scope
    USE_KIN = not args.no_kinship
    USE_FOUNDER = False  # legacy E measured negative; kept off (flag ignored)
    USE_GRAN = not args.no_gran
    USE_CLAUSE = not args.no_clause
    USE_KIN2 = not args.no_kin2
    rows = [json.loads(l) for l in open(args.gold, encoding="utf-8")]
    if args.limit: rows = rows[:args.limit]
    outdir = Path(args.out); outdir.mkdir(parents=True, exist_ok=True)
    em = f1 = 0.0
    with open(outdir / "pred.jsonl", "w", encoding="utf-8") as fh:
        for r in rows:
            p = predict_v3(r)
            fh.write(json.dumps({"id": r["id"], "answers": [p]}, ensure_ascii=False) + "\n")
            g = str(r["answers"][0])
            em += 1 if norm(g) == norm(p) else 0
            f1 += B.token_f1(g, p)
    n = max(1, len(rows))
    met = {"records": len(rows), "em": em / n, "em_count": int(em), "f1": f1 / n,
           "canonical": USE_CANON, "where": USE_WHERE, "scope": USE_SCOPE,
           "kinship": USE_KIN, "founder": USE_FOUNDER, "gran": USE_GRAN,
           "clause": USE_CLAUSE, "kin2": USE_KIN2}
    (outdir / "metrics.json").write_text(json.dumps(met, indent=2) + "\n")
    print(json.dumps(met))

if __name__ == "__main__":
    main()
