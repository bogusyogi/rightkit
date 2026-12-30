# rightkit-agent-server-provider

Provider requests, inference routing, credential broker and background completions.

Provider and background requests share a credential broker and request policy. Session lookup stays in the concrete daemon. Inference qualification receives the same storage handle as the caller.

Licensed under MIT or Apache-2.0.
