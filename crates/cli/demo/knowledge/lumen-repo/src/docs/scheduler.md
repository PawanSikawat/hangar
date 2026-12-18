# Scheduler

The scheduler monitors every DAG and task, and triggers the task instances whose dependencies are met.

## Fine-tuning your Scheduler performance

`max_tis_per_query` controls how many task instances the scheduler examines in one loop. Raising it can speed up large deployments, at the cost of longer database queries.

`parsing_processes` sets how many processes parse DAG files at once.

## Running more than one scheduler

Several schedulers can run at once for high availability, each with its own `SchedulerJob` loop; they coordinate through row-level locks in the metadata database.

Back to the [README](../README.md).
