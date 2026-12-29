# Threat model

A participant controls the machine and can forge clocks, binaries, observations or a complete archive. Local checks catch mistakes and simple trace manipulation. They cannot prove authenticity or prevent selective submission.

- Rebuild the schedule from the suite, profile and declared participants. Reject changed pins, forged badges, reordered slots, foreign members and unknown fields. Read bounded JSON members directly without extracting ZIP paths.
- Recompute all scores from positive finite external intervals. Flag exact flatlines, duplicated halves of eight or more frames, identical traces across visits, and a greater than 2% discrepancy between the independent wall clock and either the interval sum or the requested window. Fixed pacing or collector overhead can trigger a false positive. Retain failures and rerun a fresh plan.
- Missing evidence withholds comparisons. FrameType coverage depends on the collector and driver. V1 PresentMon exports can lack that column. Unknown generation or focus counts must remain null. Optical counts, qualification rates, server timing counters and parity digests are operator attestations.
- Every local bundle is **Custom**, including synthetic fixtures. **VerifiedLab** and **CommunityVerified** are reserved for independent verification. A future ingest service needs separate authority over provenance, registered builds, session commitments, replication, archive limits and abuse controls. Never publish submitted ZIP bytes directly.

Diagnostics are optional observations with no scoring authority. Import after the timed window adds no diagnostic sampling to that window. Existing client and external collector overhead still apply. Stage times may overlap and cannot alone establish causation.
