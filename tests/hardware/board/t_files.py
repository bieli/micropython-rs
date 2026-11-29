# Files: write, read, append, list, remove (boards with a file system)
import os

has_fs = True
try:
    os.listdir()
except Exception as e:
    has_fs = False
    skip('files', 'no file system (%s)' % type(e).__name__)

if has_fs:
    try:
        name = 'hwtest.tmp'
        with open(name, 'w') as f:
            f.write('line one\n')
        with open(name, 'a') as f:
            f.write('line two\n')
        with open(name) as f:
            text = f.read()
        check('write, append, read text', text == 'line one\nline two\n', repr(text))
        data = bytes(range(256)) * 8
        with open(name, 'wb') as f:
            f.write(data)
        with open(name, 'rb') as f:
            back = f.read()
        check('write and read 2048 bytes', back == data, '%d bytes back' % len(back))
        check('listdir() lists it', name in os.listdir())
        os.remove(name)
        check('remove() deletes it', name not in os.listdir())
        kind = None
        try:
            open('no-such-file.tmp')
        except Exception as e:
            kind = type(e).__name__
        check('opening a missing file raises OSError', kind == 'OSError', str(kind))
    except Exception as e:
        done('files', e)
