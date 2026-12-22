"""Offline systemctl output fixtures for the optional traffic experiment."""
from pathlib import Path
import runpy
import unittest

probe = runpy.run_path(str(Path(__file__).with_name("traffic-accounting-probe.py")))
sample = probe["sample"]
measure = probe["measure"]
check_reset = probe["check_reset"]
check_idle = probe["check_idle"]
Unavailable = probe["Unavailable"]

BEFORE = """IPAccounting=yes
IPIngressBytes=0
IPEgressBytes=0
InvocationID=0123456789abcdef0123456789abcdef
"""
AFTER = """InvocationID=0123456789abcdef0123456789abcdef
IPEgressBytes=269764
IPIngressBytes=67812
IPAccounting=yes
"""
FRESH = """IPAccounting=yes
IPIngressBytes=0
InvocationID=fedcba9876543210fedcba9876543210
IPEgressBytes=0
"""


class CounterFixtures(unittest.TestCase):
    def test_direction_uses_worker_perspective(self):
        self.assertEqual(measure(sample(BEFORE), sample(AFTER)), (67812, 269764))
        swapped = (
            AFTER.replace("IPEgressBytes=269764", "IPEgressBytes=67812")
            .replace("IPIngressBytes=67812", "IPIngressBytes=269764")
        )
        with self.assertRaises(Unavailable):
            measure(sample(BEFORE), sample(swapped))

    def test_idle_control_rejects_unrelated_activity_and_restarts(self):
        check_idle(sample(BEFORE), sample(BEFORE))
        for changed in (FRESH, BEFORE.replace("IngressBytes=0", "IngressBytes=1"),
                        BEFORE.replace("EgressBytes=0", "EgressBytes=1")):
            with self.subTest(changed=changed), self.assertRaises(Unavailable):
                check_idle(sample(BEFORE), sample(changed))

    def test_stale_reset_and_counter_decreases_are_rejected(self):
        check_reset(sample(AFTER), sample(FRESH))
        for invalid in (BEFORE, FRESH.replace("IngressBytes=0", "IngressBytes=1"),
                        FRESH.replace("EgressBytes=0", "EgressBytes=1")):
            with self.subTest(invalid=invalid), self.assertRaises(Unavailable):
                check_reset(sample(AFTER), sample(invalid))
        for before, after in ((BEFORE, FRESH), (AFTER, BEFORE), (BEFORE, BEFORE)):
            with self.subTest(after=after), self.assertRaises(Unavailable):
                measure(sample(before), sample(after))

    def test_unavailable_is_not_a_zero_counter(self):
        for invalid in (
            BEFORE.replace("IPAccounting=yes", "IPAccounting=no"),
            BEFORE.replace("IPIngressBytes=0", "IPIngressBytes=[not set]"),
            BEFORE.replace("IPEgressBytes=0", "IPEgressBytes=18446744073709551615"),
            BEFORE.replace("IPEgressBytes=0", "IPEgressBytes=18446744073709551616"),
            BEFORE.replace("IPIngressBytes=0\n", ""),
            BEFORE.replace("InvocationID=", "OtherProperty="),
            BEFORE.replace("0123456789abcdef" * 2, "0" * 32),
        ):
            with self.subTest(invalid=invalid), self.assertRaises(Unavailable):
                sample(invalid)
