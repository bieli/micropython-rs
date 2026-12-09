# Text methods of bytes and bytearray, bytes % args, str index/partition
line = b'  GET /index.html HTTP/1.1\r\n'
print(line.split(), line.strip(), line.lstrip(), line.rstrip(), line.strip(b' \r\n'))
print(b'a,b,,c'.split(b','), b'a,b,c'.split(b',', 1), b'  a  b  '.split(None, 1), b''.split(), b'x'.split(b','))
print(b' '.join([b'a', b'b', bytearray(b'c')]), b''.join([]), b', '.join((b'1', b'2')), bytearray(b'-').join([b'a', b'b']))
print(b'Hello World'.upper(), b'Hello World'.lower(), b'\xff\xc5abc'.upper())
print(b'banana'.count(b'an'), b'banana'.count(b'a'), b'aaa'.count(b'aa'), b'abc'.count(b''))
print(b'123'.isdigit(), b'12a'.isdigit(), b''.isdigit(), b'abc'.isalpha(), b' \t\n'.isspace(), b'a1'.isalnum(), b'AB1'.isupper(), b'ab'.islower(), b'1'.isupper())
print(b'banana'.find(b'an'), b'banana'.rfind(b'an'), b'banana'.find(b'an', 2), b'banana'.find(b'an', 2, 4), b'banana'.find(b'x'), b'banana'.find(b'a', -2), b'ab'.find(b'', 5))
print(b'banana'.index(b'na'), b'banana'.rindex(b'na'))
try:
    b'banana'.index(b'x')
except ValueError:
    print('ValueError')
print(b'key: value: x'.partition(b': '), b'key: value: x'.rpartition(b': '), b'abc'.partition(b'x'), b'abc'.rpartition(b'x'))
print(bytearray(b'a=b').partition(b'='), bytearray(b'  x ').strip(), bytearray(b'a b').split(), bytearray(b'ab').upper())
print(b'a-b-c'.replace(b'-', b'+'), b'aaa'.replace(b'a', b'bb'), b'abc'.replace(b'', b'-'), b'abc'.replace(b'x', b'y'), bytearray(b'xy').replace(b'x', b'z'))
print(b'%s=%d' % (b'temp', 21), b'%5s|%-5s|' % (b'ab', b'cd'), b'%.2s' % b'abcdef', b'%x %X %o' % (255, 255, 8))
print(b'%c%c' % (65, b'B'), b'%b' % bytearray(b'ba'), b'100%%' % (), b'%(a)s-%(b)d' % {b'a': b'x', b'b': 2})
print(b'%r %a' % (b'q', 'q'), b'%05d|%+d' % (42, 7), bytearray(b'%s!') % b'hi', b'%s' % memoryview(b'mv'))
for bad in [lambda: b'%s' % 'str', lambda: b'%c' % 256, lambda: b'%s %s' % b'one', lambda: b'%d' % b'x']:
    try:
        bad()
        print('no error')
    except (TypeError, ValueError, OverflowError) as e:
        print(type(e).__name__)
data = b'GET / HTTP/1.0\r\nHost: x\r\n\r\nbody'
head, _, body = data.partition(b'\r\n\r\n')
print([l.split(b': ', 1) for l in head.split(b'\r\n')[1:]], body)
s = 'key=value=x'
print(s.partition('='), s.rpartition('='), s.partition('#'), s.rpartition('#'), 'ąbc'.partition('b'))
print(s.index('='), s.rindex('='), 'aXbX'.index('X', 2))
try:
    s.index('#')
except ValueError:
    print('ValueError')
try:
    s.rindex('=', 20)
except ValueError:
    print('ValueError')
