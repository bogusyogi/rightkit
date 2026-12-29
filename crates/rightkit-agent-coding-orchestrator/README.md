# rightkit-agent-coding-orchestrator

Base layer of coding-agent orchestration: teams, governance, personas, role packs, repository map, bakeoff and proof harnesses.

Split out of `rightkit-agent-orchestration`, which re-exports it; take that crate unless you need only this layer.

Features: `coding-repo-graph` adds `coding::repo_map` and skeletonization; `os-keyring` adds the OS credential store for providers and the router. Both are off by default.
