# Hybrid Cinematic 2.5D V1 — partial QA checkpoint

Status: PARTIAL; not approved for integration or release.

Base native commit: 66949e1468fc3ba39fa106691e470024cd84e999.
Character branch inspected: 8a240802f5dfdfab3c5d4cfcd1abc8c93fa8b77f.

The separately delivered AURORA_AI_Hybrid_Cinematic_2_5D_QA_V1.zip contains the complete diagnostic authoring sources, baseline INP, modified INP, original reference and cel assets, and rendered evidence. No binary art is published by this checkpoint.

Baseline V3.4 RC3 INP SHA-256: e59ad3e78300c63d9f3259a67d1f28073d0185e77e35ca21a407fe71cb228a04
Experimental V1 INP SHA-256: 4365691a377b1f307c83e473f04285ea847190722e5f0211ed3901ea486d3e1d

Four new authored timelines: HybridWaveFull, HybridWaveSmall, HybridPresentStudy, HybridSpeakingPresent. All 134 old textures, all original nodes/parameters and seven original timelines are unchanged. No new artwork. Python/C diagnostic checks covered 423 frames, 1680 subframe selector checks and 15,009,060 visible-triangle checks; no nonpositive triangles found. These are not native SDK or Windows application tests. Visible discontinuity at the old-arm/cel switch remains, and headset touch and true palm-up art are missing. Artistic acceptance is pending.

Do not enable the Cinematic mode or alter existing display modes, microphone, speech or network policies on this branch until native and artistic gates pass. This is a provenance checkpoint, not a Rust runtime implementation. The full source and evidence are in the QA archive, not in this Git commit.
