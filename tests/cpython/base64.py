# binascii: base64 both ways (CPython skips characters outside the alphabet), str and bytes rfind
import binascii
for d in [b'', b'f', b'fo', b'foo', b'foob', b'fooba', b'foobar', bytes(range(256)), bytearray(b'me:pw'), memoryview(b'xyzw')[1:]]:
    e = binascii.b2a_base64(d)
    print(e[:24], binascii.a2b_base64(e) == bytes(d), binascii.a2b_base64(e.decode()) == bytes(d))
print(binascii.a2b_base64('Zm9v\nYmFy\n'), binascii.a2b_base64(b'Zg=='), binascii.a2b_base64(b'Zm8='), binascii.a2b_base64('Zg===x'))
for bad in ['Zg', 'Zm8', 'Z', 'Zg=']:
    try:
        binascii.a2b_base64(bad)
        print('no error', bad)
    except ValueError:
        print('error', bad)
s = 'a/b/c.txt'
print(s.rfind('/'), s.rfind('x'), s.rfind(''), s.rfind('/', 0, 3), s.rfind('/', 2), 'ąbąb'.rfind('b'), s.find('/'))
b = b'a/b/c'
print(b.rfind(b'/'), b.rfind(b'z'), b.rfind(b''), bytearray(b'xyx').rfind(b'x'), b'ab'.rfind(b'abc'))
