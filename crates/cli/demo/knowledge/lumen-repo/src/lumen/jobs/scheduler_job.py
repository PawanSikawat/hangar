"""The scheduler job: picks the task instances to queue on each loop."""

import logging

log = logging.getLogger(__name__)


class SchedulerJob:
    """Runs the scheduling loop until it is stopped."""

    def run(self):
        while self.heartbeat():
            self._do_scheduling()


def max_jobs_per_loop(conf):
    """How many task instances one loop may queue: `[scheduler] max_batch_size`."""
    return conf.getint("scheduler", "max_batch_size")
