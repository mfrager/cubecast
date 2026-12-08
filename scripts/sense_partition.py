#!/usr/bin/env python3
"""Temporal-collaboration sense partitioner (generic, no title strings).

A same-label title with years [Y1, Y2] merges two senses under one subject
key in kb.txt. This module partitions a union answer list into per-sense
clusters using each candidate's career timing from the *rest* of the KB
(the ambiguous title itself is excluded to avoid leakage):

- career(person) = (lo, hi, median) over release_years of OTHER films the
  person starred in / directed / wrote.
- Bounds veto: a career ending 8+ years before Y cannot belong to sense Y;
  a career starting 8+ years after Y cannot belong to sense Y.
  (Covers died-before-remake / born-after-original, the strongest no-leak
  signal for large year gaps.)
- Otherwise assign to nearest sense year by median.

Selection among clusters is a declared prior (earliest/latest/largest),
recorded in metadata — never fitted per title.
"""

from __future__ import annotations

import re

YEAR_RE = re.compile(r"\d{4}")
VETO_WINDOW = 8


def norm(s: str) -> str:
    return str(s).strip().lower()


def film_sense_years(subj_index: dict, title: str) -> list[int]:
    years = set()
    for p, o in subj_index.get(norm(title), []):
        if p == "release_year" and YEAR_RE.fullmatch(str(o).strip()):
            years.add(int(str(o).strip()))
    return sorted(years)


def person_career(obj_index: dict, subj_index: dict, person: str,
                  exclude_title: str = "") -> tuple[int | None, int | None, float | None]:
    """(lo, hi, median) over OTHER films. Excludes the ambiguous title."""
    excl = norm(exclude_title)
    yrs: list[int] = []
    for p, s in obj_index.get(norm(person), []):
        if p not in ("starred_actors", "directed_by", "written_by"):
            continue
        if norm(s) == excl:
            continue
        for pp, o in subj_index.get(norm(s), []):
            if pp == "release_year" and YEAR_RE.fullmatch(str(o).strip()):
                yrs.append(int(str(o).strip()))
    if not yrs:
        return None, None, None
    yrs.sort()
    mid = yrs[len(yrs) // 2] if len(yrs) % 2 else (yrs[len(yrs) // 2 - 1] + yrs[len(yrs) // 2]) / 2
    return yrs[0], yrs[-1], float(mid)


def partition(title_years: list[int], answers: list[str],
              career_fn) -> dict[int, list[str]]:
    """Map each sense year -> answers assigned to it. Unassignable -> nearest."""
    clusters: dict[int, list[str]] = {y: [] for y in title_years}
    for a in answers:
        lo, hi, med = career_fn(a)
        if med is None:
            continue  # no signal: leave unassigned (caller keeps union fallback)
        allowed = list(title_years)
        if lo is not None and hi is not None:
            vetoed = [y for y in title_years if hi < y - VETO_WINDOW or lo > y + VETO_WINDOW]
            if len(vetoed) < len(title_years):
                allowed = [y for y in title_years if y not in vetoed]
        best = min(allowed, key=lambda y: abs(med - y))
        clusters[best].append(a)
    return clusters


def select(clusters: dict[int, list[str]], policy: str) -> list[str] | None:
    """Pick one cluster under a declared prior. None = keep union."""
    if policy == "none" or not clusters:
        return None
    if policy == "earliest":
        return clusters[min(clusters)]
    if policy == "latest":
        return clusters[max(clusters)]
    if policy == "largest":
        best = max(clusters, key=lambda y: (len(clusters[y]), -y))
        return clusters[best]
    raise ValueError(f"unknown sense policy {policy!r}")
