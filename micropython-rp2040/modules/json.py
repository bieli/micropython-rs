# json (ujson): MicroPython's json module: dumps/loads, dump/load (a stream's
# write/read). Without recursion (an explicit stack), so nesting doesn't
# take Python's call depth (a few calls on this board).
#
#   json.dumps({'a': [1, 2.5, None, True]})   # '{"a": [1, 2.5, null, true]}'
#   json.loads('{"a": [1, 2]}')               # {'a': [1, 2]}

_ESC = {'"': '\\"', '\\': '\\\\', '\n': '\\n', '\r': '\\r', '\t': '\\t', '\b': '\\b', '\f': '\\f'}
_UNESC = {'"': '"', '\\': '\\', '/': '/', 'b': '\b', 'f': '\f', 'n': '\n', 'r': '\r', 't': '\t'}
_WS = ' \t\n\r'
_NUM = '+-0123456789.eE'


def _quote(s):
    out = ['"']
    for c in s:
        e = _ESC.get(c)
        if e is not None:
            out.append(e)
        elif ord(c) < 32:
            out.append('\\u%04x' % ord(c))
        else:
            out.append(c)
    out.append('"')
    return ''.join(out)


def dumps(obj, separators=None):
    item_sep, key_sep = separators if separators else (', ', ': ')
    out = []
    # Work to do, last first: (True, text) is text as it is, (False, v) a value
    todo = [(False, obj)]
    while todo:
        raw, v = todo.pop()
        if raw:
            out.append(v)
        elif v is None:
            out.append('null')
        elif v is True:
            out.append('true')
        elif v is False:
            out.append('false')
        elif isinstance(v, str):
            out.append(_quote(v))
        elif isinstance(v, (int, float)):
            out.append(repr(v))
        elif isinstance(v, dict):
            items = list(v.items())
            todo.append((True, '}'))
            k = len(items) - 1
            while k >= 0:
                key, val = items[k]
                if not isinstance(key, str):
                    key = dumps(key)
                todo.append((False, val))
                todo.append((True, _quote(key) + key_sep))
                if k:
                    todo.append((True, item_sep))
                k -= 1
            todo.append((True, '{'))
        elif isinstance(v, (list, tuple)):
            todo.append((True, ']'))
            k = len(v) - 1
            while k >= 0:
                todo.append((False, v[k]))
                if k:
                    todo.append((True, item_sep))
                k -= 1
            todo.append((True, '['))
        else:
            raise TypeError('not JSON serializable')
    return ''.join(out)


def _ws(s, i):
    n = len(s)
    while i < n and s[i] in _WS:
        i += 1
    return i


def _string(s, i):
    # s[i] is the opening quote; returns the text and the index after it
    i += 1
    out = []
    while True:
        q = s.find('"', i)
        b = s.find('\\', i)
        if q < 0:
            raise ValueError('unterminated string')
        if b < 0 or q < b:
            out.append(s[i:q])
            return ''.join(out), q + 1
        out.append(s[i:b])
        c = s[b + 1:b + 2]
        if c == 'u':
            code = int(s[b + 2:b + 6], 16)
            i = b + 6
            if 0xD800 <= code < 0xDC00 and s[i:i + 2] == '\\u':
                low = int(s[i + 2:i + 6], 16)
                if 0xDC00 <= low < 0xE000:
                    code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00)
                    i += 6
            out.append(chr(code))
        else:
            e = _UNESC.get(c)
            if e is None:
                raise ValueError('bad escape')
            out.append(e)
            i = b + 2


def _key(s, i):
    # A dict key and its ':'; returns the key and the index after the ':'
    i = _ws(s, i)
    if s[i:i + 1] != '"':
        raise ValueError('expected a key')
    k, i = _string(s, i)
    i = _ws(s, i)
    if s[i:i + 1] != ':':
        raise ValueError("expected ':'")
    return k, i + 1


def loads(s):
    if not isinstance(s, str):
        s = s.decode()
    n = len(s)
    i = 0
    stack = []                  # the open lists and dicts
    keys = []                   # each one's key being read (dicts)
    while True:
        # A value (or an empty list or dict)
        i = _ws(s, i)
        c = s[i:i + 1]
        if c == '{':
            i = _ws(s, i + 1)
            if s[i:i + 1] == '}':
                v = {}
                i += 1
            else:
                k, i = _key(s, i)
                stack.append({})
                keys.append(k)
                continue
        elif c == '[':
            i = _ws(s, i + 1)
            if s[i:i + 1] == ']':
                v = []
                i += 1
            else:
                stack.append([])
                keys.append(None)
                continue
        elif c == '"':
            v, i = _string(s, i)
        elif s[i:i + 4] == 'true':
            v, i = True, i + 4
        elif s[i:i + 5] == 'false':
            v, i = False, i + 5
        elif s[i:i + 4] == 'null':
            v, i = None, i + 4
        elif c and c in _NUM:
            j = i
            while j < n and s[j] in _NUM:
                j += 1
            t = s[i:j]
            if '.' in t or 'e' in t or 'E' in t:
                v = float(t)
            else:
                v = int(t)
            i = j
        else:
            raise ValueError('syntax error')
        # The value goes into the open list or dict; then a ',' (the next
        # value) or a closing bracket (the container is the value)
        while True:
            if not stack:
                if _ws(s, i) != n:
                    raise ValueError('extra data')
                return v
            top = stack[-1]
            if keys[-1] is None:
                top.append(v)
            else:
                top[keys[-1]] = v
            i = _ws(s, i)
            c = s[i:i + 1]
            i += 1
            if c == ',':
                if keys[-1] is not None:
                    k, i = _key(s, i)
                    keys[-1] = k
                break
            if c == (']' if keys[-1] is None else '}'):
                v = stack.pop()
                keys.pop()
                continue
            raise ValueError('syntax error')


def dump(obj, stream, separators=None):
    stream.write(dumps(obj, separators))


def load(stream):
    return loads(stream.read())
