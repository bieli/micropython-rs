# Memory: allocation and collection; MemoryError and RecursionError are
# errors the script can catch, not crashes
import gc

try:
    gc.collect()
    before = gc.mem_free()
    junk = ['item %d' % i for i in range(300)]
    check('300 strings allocated', len(junk) == 300 and gc.mem_free() < before)
    junk = None
    gc.collect()
    after = gc.mem_free()
    check('gc.collect() frees them', after >= before - 512, '%d -> %d' % (before, after))
except Exception as e:
    done('heap', e)

kind = None
try:
    x = 'x' * 100000000
except Exception as e:
    kind = type(e).__name__
check('a huge allocation raises MemoryError', kind == 'MemoryError', str(kind))


def deep(n):
    return deep(n + 1)


kind = None
try:
    deep(0)
except Exception as e:
    kind = type(e).__name__
check('endless recursion raises RecursionError', kind == 'RecursionError', str(kind))

depth = [0]


def dive(n):
    depth[0] = n
    dive(n + 1)


try:
    dive(1)
except RecursionError:
    pass
check('nested calls allowed at the top level', depth[0] >= 4, '%d' % depth[0])
s = 0
for i in range(20000):
    s += i
check('20000-pass loop', s == 199990000)
