"""xrprobe scenario for tools/test-hand-xr.py: both controllers held in front of the head with Monado's simulated hand
tracking on and a light curl; once the app reports the hand view on, the right thumb touches A (a_touch)."""
import time


def run(s):
    b = s.body
    for i, x in ((0, -0.14), (1, 0.14)):
        b.place(i, (x, 1.40, -0.32))
        b.hand(i).bools["hand_tracking_active"] = True
        b.hand(i).hand_curl = [0.0, 0.2, 0.3, 0.3, 0.3]
    b.head((0.0, 1.6, 0.0))
    s.check("hand view switched on by the app", s.wait_for(lambda: bool(s.state.one("hand_view_on")), 60))
    b.right.bools["a_touch"] = True
    b.right.hand_curl[0] = 0.8  # the thumb curls as it rests on A
    s.check("app sees the right thumb on A", s.wait_for(lambda: bool(s.state.one("right_a_touch")), 20))
    b.hold(8)
