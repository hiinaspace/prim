import sys,time
sys.path.insert(0,'tools'); sys.path.insert(0,'tools/desktop-rig')
import rig, os
from pathlib import Path
d=rig.Desktop(Path('/tmp/podsmoke'), sys.argv[1], mesa=os.environ.get("PRIM_RIG_MESA"))
t=time.time()
try:
    d.start()
    print("started in %.1fs"%(time.time()-t), "host", d.host_registered(), "wl", d.wl, "toplevels", d.toplevels())
except Exception as e:
    print("FAILED:", e)
    for f in sorted(Path('/tmp/podsmoke').glob('*.log')):
        print("==", f.name); print(f.read_text()[-700:])
finally:
    d.stop()
    print("clean:", d.rig.report)
