"""The scheduler job: picks the task instances to queue on each loop."""

import logging

log = logging.getLogger(__name__)


class SchedulerJob:
    """Runs the scheduling loop until it is stopped."""

    def run(self):
        while self.heartbeat():
            self._do_scheduling()


def max_tis_per_loop(conf):
    """How many task instances one loop may queue: `[scheduler] max_tis_per_query`."""
    return conf.getint("scheduler", "max_tis_per_query")
