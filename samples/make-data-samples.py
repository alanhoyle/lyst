#!/usr/bin/env python3
"""Writes the data-file samples: spreadsheets, NumPy arrays and R files.

Each is written by that format's usual Python writer, not by lyst's own
code, so they test lyst against what other programs produce:

    python3 -m venv /tmp/venv
    /tmp/venv/bin/pip install numpy pandas openpyxl odfpy pyreadr
    /tmp/venv/bin/python samples/make-data-samples.py

The data is fixed, so rerunning makes the same tables (the files' bytes
can differ, as some writers stamp the time).
"""

import datetime as dt
from pathlib import Path

import numpy as np
import pandas as pd
import pyreadr

HERE = Path(__file__).parent

# A small expression study: samples, their conditions, and gene counts.
samples = pd.DataFrame(
    {
        "sample": ["S1", "S2", "S3", "S4", "S5", "S6"],
        "condition": pd.Categorical(
            ["control", "control", "treated", "treated", "treated", "control"]
        ),
        "collected": [
            dt.date(2024, 3, 4),
            dt.date(2024, 3, 4),
            dt.date(2024, 3, 11),
            dt.date(2024, 3, 11),
            None,
            dt.date(2024, 3, 18),
        ],
        "reads_m": [41.2, 38.9, 44.0, None, 39.5, 40.1],
        "passed_qc": [True, True, True, False, True, True],
    }
)
genes = ["BRCA1", "TP53", "EGFR", "MYC", "GAPDH"]
counts = np.array(
    [
        [120, 98, 310, 295, 330, 101],
        [455, 470, 210, 199, 230, 461],
        [33, 29, 88, 91, 79, 30],
        [801, 760, 1502, 1490, 1610, 790],
        [9020, 8875, 9100, 8990, 9050, 8930],
    ],
    dtype=np.int32,
)
counts_df = pd.DataFrame(counts, columns=samples["sample"])
counts_df.insert(0, "gene", genes)

# Spreadsheets: two sheets each.
with pd.ExcelWriter(HERE / "study.xlsx", engine="openpyxl") as w:
    samples.to_excel(w, sheet_name="Samples", index=False)
    counts_df.to_excel(w, sheet_name="Counts", index=False)
with pd.ExcelWriter(HERE / "study.ods", engine="odf") as w:
    samples.to_excel(w, sheet_name="Samples", index=False)
    counts_df.to_excel(w, sheet_name="Counts", index=False)

# NumPy: a matrix, and an .npz of arrays of several types.
np.save(HERE / "counts.npy", counts.astype(np.float64) / counts.sum(axis=0) * 1e6)
np.savez_compressed(
    HERE / "study.npz",
    counts=counts,
    genes=np.array(genes),
    collected=np.array(["2024-03-04", "2024-03-11", "NaT"], dtype="datetime64[D]"),
    passed_qc=samples["passed_qc"].to_numpy(),
    replicates=np.arange(24, dtype=np.int16).reshape(2, 3, 4),
)

# R: a data frame (factor, Date, NA) as .rds, and as a workspace.
pyreadr.write_rds(HERE / "samples.rds", samples, compress="gzip")
pyreadr.write_rdata(HERE / "counts.RData", counts_df, df_name="counts")
