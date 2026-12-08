# struct: values packed into bytes and back (sensor registers, packets)
# Prints what CPython prints. (No native 'l': CPython's is 8 bytes on a PC.)
import struct

# Sizes, byte orders, alignment
print(struct.calcsize('<bhiq'), struct.calcsize('>HIQ'), struct.calcsize('!4s'), struct.calcsize(''))
print(struct.calcsize('bi'), struct.calcsize('@bh'), struct.calcsize('=bi'), struct.calcsize('bq'), struct.calcsize('b0i'))
print(struct.calcsize('<3B 2h'), struct.calcsize('<10x'), struct.calcsize('<?c'))

# Packing
print(struct.pack('<h', 258), struct.pack('>h', 258), struct.pack('!H', 0xABCD))
print(struct.pack('<bBhHiI', -1, 255, -2, 65535, -3, 4294967295))
print(struct.pack('<qQ', -1, 0x7fffffffffffffff), struct.pack('>q', -2))
print(struct.pack('bi', 1, 2), struct.pack('<bi', 1, 2), struct.pack('>bi', 1, 2))
print(struct.pack('<3B', 1, 2, 3), struct.pack('<2x B', 7), struct.pack('<?', 5), struct.pack('<??', 0, []))
print(struct.pack('<4s', b'ab'), struct.pack('<2s', b'abcd'), struct.pack('<0s', b'x'), struct.pack('3s', bytearray(b'xyz')))
print(struct.pack('<c', b'A'), struct.pack('<h', True), struct.pack('<I', 0))
print(struct.pack(b'<H', 1), struct.pack('<fd', 1.5, -2.25), struct.pack('>f', 2), struct.pack('<d', 0.5))
print(type(struct.pack('<h', 1)) == bytes)

# Unpacking
print(struct.unpack('<h', b'\x02\x01'), struct.unpack('>h', b'\x02\x01'), struct.unpack('<H', b'\xff\xff'))
print(struct.unpack('<bBhHiI', b'\xff\xff\xfe\xff\xff\xff\xfd\xff\xff\xff\xff\xff\xff\xff'))
print(struct.unpack('<q', b'\xff' * 8), struct.unpack('>Q', b'\x7f' + b'\xff' * 7))
print(struct.unpack('<3B', b'abc'), struct.unpack('<2xB', b'\x00\x00\x09'), struct.unpack('<??', b'\x00\x07'))
print(struct.unpack('<4s', b'abcd'), struct.unpack('<cc', b'xy'), struct.unpack('<0s', b''))
print(struct.unpack('<fd', struct.pack('<fd', 1.5, -2.25)), struct.unpack('>f', b'\x40\x00\x00\x00'))
print(struct.unpack('bi', b'\x01\x00\x00\x00\x02\x00\x00\x00'))
print(struct.unpack('<hh', bytearray(b'\x01\x00\x02\x00')))

# At an offset
data = b'\x00\x01\x02\x03\x04\x05'
print(struct.unpack_from('<H', data), struct.unpack_from('<H', data, 2), struct.unpack_from('<H', data, -2))
print(struct.unpack_from('>2B', data, 4), struct.unpack_from('<0s', data, 6))
buf = bytearray(8)
print(struct.pack_into('<hH', buf, 1, -1, 0x1234), buf)
struct.pack_into('>H', buf, -2, 0xABCD)
print(buf)
struct.pack_into('<4x', buf, 0)
print(buf)

# A sensor's registers: 3 little-endian int16 (an accelerometer's X, Y, Z)
raw = bytearray(b'\x10\x00\xf0\xff\x00\x04')
x, y, z = struct.unpack('<3h', raw)
print(x, y, z, [v / 1024 for v in (x, y, z)])

# A packet: a header and a payload
packet = struct.pack('>BHI', 1, 512, 123456) + b'payload'
kind, length, seq = struct.unpack_from('>BHI', packet)
print(kind, length, seq, packet[struct.calcsize('>BHI'):])

# Errors (CPython: struct.error; here ValueError or TypeError)
for fmt, args in [('<B', (256,)), ('<b', (-129,)), ('<h', (40000,)), ('<I', (-1,)), ('<Q', (-1,)),
                  ('<B', ()), ('<B', (1, 2)), ('<z', (1,)), ('<3', ()), ('h<', (1,)),
                  ('<h', (1.5,)), ('<h', ('1',)), ('<3s', ('ab',)), ('<c', (b'ab',)), ('<c', (65,))]:
    try:
        struct.pack(fmt, *args)
        print(fmt, 'packed')
    except Exception:
        print(fmt, 'error')
for fmt, data in [('<h', b'\x01'), ('<h', b'\x01\x02\x03'), ('<h', 'ab')]:
    try:
        struct.unpack(fmt, data)
        print(fmt, 'unpacked')
    except Exception:
        print(fmt, 'error')
for args in [(b'\x01\x02', 1), (b'\x01\x02', -3), (b'\x01\x02', 3)]:
    try:
        struct.unpack_from('<h', *args)
        print(args[1], 'unpacked')
    except Exception:
        print(args[1], 'error')
try:
    struct.pack_into('<h', bytearray(1), 0, 1)
except Exception:
    print('pack_into: too small')
try:
    struct.pack_into('<h', b'ab', 0, 1)
except Exception:
    print('pack_into: bytes')

# iter_unpack: one tuple per record
records = struct.pack('<hB', 1, 2) + struct.pack('<hB', -3, 4)
print(list(struct.iter_unpack('<hB', records)), [r for r in struct.iter_unpack('>H', bytearray(b'\x00\x01\x00\x02'))])
print(list(struct.iter_unpack('<h', b'')))
for fmt, data in [('<h', b'\x01\x02\x03'), ('', b''), ('<x', b'\x00\x00')]:
    try:
        print(fmt, list(struct.iter_unpack(fmt, data)))
    except Exception:
        print(fmt, 'error')

# Struct: a format kept, with the same methods
s = struct.Struct('<HhB')
print(s.size, s.format, type(s) == struct.Struct, isinstance(s, struct.Struct), isinstance(b'', struct.Struct))
data = s.pack(1, -2, 3)
print(data, s.unpack(data), s.unpack_from(b'\x00' + data, 1), list(s.iter_unpack(data + data)))
buf = bytearray(7)
s.pack_into(buf, 2, 0xABCD, -1, 9)
print(buf, struct.Struct('>I').unpack(b'\x00\x00\x01\x00'), struct.Struct(b'<q').size)
unpack = struct.Struct('>H').unpack
print(unpack(b'\x12\x34'), [struct.Struct(f).size for f in ('', 'bi', '<10s', '=bi')])
try:
    struct.Struct('<z')
except Exception:
    print('Struct: bad format')
try:
    s.pack(1, 2)
except Exception:
    print('Struct: 2 values for 3')
try:
    s.unpack(b'\x00')
except Exception:
    print('Struct: 1 byte for 5')
