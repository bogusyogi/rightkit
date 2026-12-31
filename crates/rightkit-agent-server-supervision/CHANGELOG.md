# Changelog

## 0.1.2

- `MutationDrainFence::try_admit` admits a mutation and returns a `MutationAdmission`; an eviction now waits for admitted mutations, and `activeMutations` reports them. With a zero timeout an eviction gives up at once instead of holding the gate closed.

## 0.1.1

- Add `idle_fence`: the idle-eviction mutation fence, its counters and `idle_resource_metrics`, moved from `rightkit-agent-server-access`.

## 0.1.0

- Extracted from `rightkit-agent-server`. Agent daemon discovery, process ownership, lifecycle and client presence.
