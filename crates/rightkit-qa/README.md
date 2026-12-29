# RightKit QA recovery

Use the [shared journey runner](../../docs/RUNNING-JOURNEYS.md) for desktop QA.
The only binary here is `rightkit-recover-journal recover-pending`. Use it solely
to restore pending journals after interruption, with the affected app stopped.
Preserve unresolved journals for review. Recovery grants no test verdict.

Existing library consumers still need migration. New desktop journeys use Go,
the private dev entry & externally observed readback.
