# Contributing

This repository is unreleased development software. Start with `README.md`, `AGENTS.md`, and the six English specifications under `docs/`. Select a dependency-ready item from `docs/IMPLEMENTATION_PLAN.md`; do not create a parallel roadmap, ADR, design note, or TODO board.

Prefer one narrow, executable vertical slice. State its interface, evidence class, and verification before editing. Run the focused check, then `./scripts/check.sh` and every affected specialized gate. Compilation, synthetic, live, device, parity, and release evidence are distinct.

Do not publish packages or submit passwords, Guard codes, QR URIs, refresh/session tokens, Depot Keys, CDN tokens, signed URLs, proxy authorization, raw account captures, proprietary content, or unreviewed fixtures. Use only accounts and content you own or are explicitly authorized to use.

Do not copy or mechanically translate SteamKit2 or DepotDownloader implementation code or generated output. Public behavior, independent conformance tests, and black-box comparisons are allowed when the exact source/commit and observation are recorded. External schemas require exact commit/path/SHA-256/import locks and independently maintained generated output.

Update the affected authoritative English specification in the same change. Append exact observed evidence to `progress.md`; do not turn the evidence log into current status or a work queue.
