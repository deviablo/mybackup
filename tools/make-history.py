#!/usr/bin/env python3
"""Gives a demo folder that was set up already four weeks of history, for screenshots: make-history.py /tmp/demo"""
import json, sys, uuid, datetime as d
p = sys.argv[1] + "/Settings/"
c = json.load(open(p + "config.json"))
now = d.datetime.now().astimezone()
at = lambda days: (now - d.timedelta(days=days)).replace(hour=20, minute=0, second=3).isoformat()
def run(first, last, outcome, items=()):
    n = {k: sum(i["Op"] == k for i in items) for k in ("New", "Changed", "Deleted")}
    return {"Id": str(uuid.uuid4()), "From": at(first), "At": at(last), "Runs": first - last + 1, "Drive": c["DriveName"], "Trigger": "Scheduled", "Outcome": outcome, **n, "Items": list(items)}
f = lambda op, folder, file, size: {"Op": op, "Folder": folder, "File": file, "Size": size}
log = [run(1, 1, "Ok", [f("Changed", "Documents", "Household budget.ods", 62900), f("Deleted", "Desktop", "Old.txt", 900)]), run(7, 2, "NoChanges"), run(8, 8, "Ok", [f("Deleted", "Pictures", "Duplicate.jpg", 2900000)]),
       run(18, 9, "NoChanges"), run(19, 19, "Ok", [f("Changed", "Documents", "Notes.txt", 2100), f("Changed", "Everything else", "Projects/Quote.odt", 46000)]), run(27, 20, "NoChanges"), run(28, 28, "Ok", [f("New", "Pictures", "Summer vacation/IMG_%d.jpg" % (2000 + i), 3000000) for i in range(20)])]
json.dump(log, open(p + "log.json", "w"))
