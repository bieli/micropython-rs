# memoryview: a window on bytes or a bytearray, without copying them
# Prints what CPython prints.

buf = bytearray(b'hello world')
mv = memoryview(buf)
print(len(mv), mv[0], mv[-1], type(mv) == memoryview, isinstance(mv, memoryview))
print(mv == b'hello world', mv == buf, b'hello world' == mv, mv != b'x', bool(mv), bool(memoryview(b'')))
print(bytes(mv), mv.tobytes(), mv.hex(), mv[:5].tolist(), list(mv[6:]), sum(mv[:2]))
print(104 in mv, 200 in mv, [b for b in mv[1:4]], bytearray(mv[:2]))

# Slices are views: writing through one changes the bytearray
part = mv[6:]
print(len(part), bytes(part), part[0], part[-1])
part[0] = ord('W')
print(buf)
mv[0:5] = b'HELLO'
print(buf, bytes(part))
part[1:3] = bytearray(b'OR')
print(buf)
part[:] = b'there'
print(buf)
mv[-1] = 33
print(buf, bytes(mv[-3:]))

# Views of views, empty and clamped slices
inner = mv[2:8][1:3]
print(bytes(inner), len(mv[5:2]), bytes(mv[100:]), bytes(mv[-100:2]), len(memoryview(mv)))
mv[2:8][1:3] = b'xy'
print(buf)

# The bytearray changes: the views see it
buf[0] = 0x68
print(mv[0], bytes(mv[:1]))

# A view on bytes is read-only
ro = memoryview(b'abc')
print(bytes(ro), ro[1], ro[1:].tobytes())
try:
    ro[0] = 1
except TypeError:
    print('TypeError read-only')

# Errors
try:
    mv[0:2] = b'abc'
except ValueError:
    print('ValueError size')
try:
    mv[0] = 256
except ValueError:
    print('ValueError 256')
try:
    mv[100]
except IndexError:
    print('IndexError get')
try:
    mv[100] = 1
except IndexError:
    print('IndexError set')
try:
    memoryview('text')
except TypeError:
    print('TypeError str')
try:
    memoryview([1, 2])
except TypeError:
    print('TypeError list')
try:
    {memoryview(bytearray(1)): 1}
except (TypeError, ValueError):
    print('unhashable')

# Reading into a part of a buffer
packet = bytearray(8)
view = memoryview(packet)
chunks = [b'ab', b'cde', b'fgh']
n = 0
for c in chunks:
    view[n:n + len(c)] = c
    n += len(c)
print(packet, n)

# Attributes
ba = bytearray(b'0123456789')
v = memoryview(ba)[2:5]
print(v.nbytes, v.readonly, v.itemsize, v.format, v.obj is ba, memoryview(b'xy').readonly, memoryview(v).obj is ba)
