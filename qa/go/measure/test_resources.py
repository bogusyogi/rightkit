import unittest
from resources import MIB, verdict

LIMITS = dict(growth_mib=8, growth_mib_min=1, idle_cpu_pct=5, handles=12, threads=4)
POLICY = {"limits": {name: LIMITS for name in ("engine", "shell", "webview")}}


def trace():
    return [(i * 15, [dict(pid=j, start=1, role=role, cpu=0, memory=MIB*100, rss=MIB*80,
                          writes=0, handles=10, threads=2, gdi=1, user=1)
                      for j, role in enumerate(POLICY["limits"])]) for i in range(61)]


def check(rows, idle=True):
    return verdict(rows, POLICY, list(POLICY["limits"]), idle)


class ResourceTests(unittest.TestCase):
    def test_each_process_can_leak(self):
        for j, role in enumerate(POLICY["limits"]):
            rows = trace()
            for t, group in rows:
                group[j]["memory"] += t * 283000
            self.assertEqual(check(rows)["failures"], [role + ": sustained memory growth"])

    def test_transient_peak(self):
        rows = trace()
        rows[30][1][1]["memory"] += 500*MIB
        self.assertEqual(check(rows)["status"], "pass")

    def test_load_plateau_requires_warm_repeat(self):
        rows = trace()
        for t, group in rows:
            if t > 300:
                group[2]["memory"] += 100*MIB
        self.assertEqual(check(rows)["status"], "blocked")

    def test_resource_leaks(self):
        for key in ("handles", "threads", "gdi", "user"):
            rows = trace()
            rows[-1][1][1][key] += 20
            self.assertEqual(check(rows)["failures"], ["shell: " + key])

    def test_paint_spin(self):
        rows = trace()
        for t, group in rows:
            group[1]["cpu"] = t*.95
        self.assertEqual(check(rows)["failures"], ["shell: idle CPU"])
        self.assertEqual(check(rows, False)["status"], "pass")

    def test_hottest_thread_is_owned_by_role(self):
        rows = trace()
        for t, group in rows:
            for j, r in enumerate(group):
                r["thread_cpu"] = {"1": t*.01, "2": t*.2*j}
        self.assertEqual(check(rows)["metrics"]["shell"]["hot_thread"],
                         dict(pid=1, tid="2", cpu_pct=20))

    def test_missing_and_restart(self):
        rows = trace()
        rows[3][1][2]["start"] += 1
        self.assertEqual(check(rows)["status"], "blocked")
        rows[3][1].pop()
        self.assertEqual(check(rows)["status"], "blocked")
        self.assertEqual(check([])["status"], "blocked")


if __name__ == "__main__":
    unittest.main()
