# ceph-volume 19.2.8·19.2.9(CentOS Storage SIG, EL10)는 Python 3.12에서 없어진 entry_points().get(group, [])을 불러 시작하자마자
# 죽는다. orbivisord와 ceph-volume@.service가 PYTHONPATH로 이 폴더를 줄 때만 읽히며, 없는 그 함수만 채운다.
import importlib.metadata as metadata

points = getattr(metadata, "EntryPoints", None)
if points is not None and not hasattr(points, "get"):
    points.get = lambda self, group, default=None: self.select(group=group)
