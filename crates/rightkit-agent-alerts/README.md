# rightkit-agent-alerts

One `Watcher` per provider turns usage meters into events: a threshold crossed (80 or 100 percent), a window reset, a limit
reached. Wording, delivery and the record of limits already announced stay in the application.

## Finished tasks (`task_results`)

Known limit: a finished task's notice is tried `FollowConfig::tries` times, `poll_every` apart, and the event is then passed
whether or not it was told. An outage longer than that (the daemon answers no `result_method` call for those tries) loses that
notice; the task's result itself stays in the daemon.
