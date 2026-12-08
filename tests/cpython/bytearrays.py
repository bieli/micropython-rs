# bytearray: bytes that change in place (buffers for readinto() and friends)
# Prints what CPython prints.

b = bytearray(4)
print(b, len(b), type(b) == bytearray, isinstance(b, bytearray), isinstance(b, bytes))
print(bytearray(), bytearray(b'ab'), bytearray([65, 66, 67]), bytearray('hi', 'utf-8'))
print(bytearray(range(3)), bytearray(bytearray(b'xy')))

# Items and slices
b = bytearray(b'hello')
b[0] = 72
b[-1] = 0x21
print(b, b[0], b[-1], b[1:3], b[:0])
b[1:3] = b'EE'
print(b)
b[1:3] = b'abcd'
print(b, len(b))
b[1:5] = b''
print(b)
b[:0] = [1, 2]
print(b)
b[len(b):] = bytearray(b'!!')
print(b)
b[:] = b
print(b)
del b[0]
del b[-1]
print(b)
del b[1:3]
print(b)
b[2:2] = b'xy'
print(b)

# A slice is a new bytearray; the original doesn't change with it
c = b[:]
c[0] = 0
print(b == c, b[0] != 0, c[0])

# Methods
b = bytearray()
b.append(1)
b.append(255)
b.extend(b'ab')
b.extend([3, 4])
b.extend(bytearray(b'Z'))
b.insert(0, 9)
b.insert(-1, 8)
b.insert(100, 7)
print(b, len(b))
print(b.pop(), b.pop(0), b)
b.remove(97)
print(b)
d = b.copy()
d.clear()
print(b, d, len(d))
b.extend(b)
print(b)

# As bytes
b = bytearray(b'abc')
print(b == b'abc', b'abc' == b, b != b'abd', b < b'abd', b'ab' in b, 98 in b)
print(b.decode(), b.hex(), b.find(b'c'), b.startswith(b'ab'), b.endswith(b'c'))
print(bytes(b), bytes(b) == b, list(b), sum(b), max(b), bool(b), bool(bytearray()))
print(b + b'd', b'0' + b, b * 2, 2 * b, b * 0, b + b'')
print(type(b + b'') == bytearray, type(b'' + b) == bytes, type(b[1:]) == bytearray, type(bytes(b)) == bytes)

# One object, every name sees the change
a = bytearray(b'12')
e = a
e[0] = 0x33
a += b'4'
print(a, e, a is e)
lst = [a]
lst[0].append(0x35)
print(a)

# Errors
try:
    b[0] = 256
except ValueError:
    print('ValueError 256')
try:
    b.append(-1)
except ValueError:
    print('ValueError -1')
try:
    bytearray()[0]
except IndexError:
    print('IndexError get')
try:
    bytearray()[0] = 1
except IndexError:
    print('IndexError set')
try:
    {bytearray(): 1}
except TypeError:
    print('TypeError unhashable')
try:
    x = b'abc'
    x[0] = 1
except TypeError:
    print('TypeError bytes')
try:
    bytearray().pop()
except IndexError:
    print('IndexError pop')
try:
    bytearray(b'a').remove(98)
except ValueError:
    print('ValueError remove')

# Lists get slice assignment and deletion too
l = [1, 2, 3, 4, 5]
l[1:3] = ['a', 'b', 'c']
print(l)
l[:2] = []
print(l)
l[len(l):] = (6, 7)
print(l)
l[:] = l
print(l)
del l[1:-1]
print(l)
l[1:1] = range(3)
print(l)
l[-2:] = 'xy'
print(l)
