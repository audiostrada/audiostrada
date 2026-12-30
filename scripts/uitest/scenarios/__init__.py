"""The acceptance scenarios: what a user does with each feature, as the manual tells it."""

import re

# The files of scenarios, in the order they are played.
FILES = ["windows", "floating", "projects", "audio", "midi", "recording", "mixing", "instruments",
         "automation", "export", "performance"]
SCENARIOS = []


class Scenario:
    def __init__(self, action, file, name):
        self.action, self.file, self.name = action, file, name
        # What it measured, for the report.
        self.figures = {}

    @property
    def label(self):
        return f"{self.file}: {self.name}"

    @property
    def slug(self):
        return re.sub(r"[^a-z0-9]+", "-", self.label.lower()).strip("-")[:60]

    def play(self, start):
        self.figures.clear()
        if self.action.__code__.co_argcount > 1:
            self.action(start, self.figures)
        else:
            self.action(start)


def scenario(name):
    """Makes a scenario of a function: it gets `start`, which starts an AudioStrada of its own
    (see `driver.app.App`), and a dictionary for its figures if it takes one."""

    def add(action):
        file = action.__module__.rsplit(".", 1)[-1]
        SCENARIOS.append(Scenario(action, file, name))
        return action

    return add
