# Big dicts (a hash index from 32 entries on) give the same answers as
# small ones: sets, deletes, order, string, tuple and number keys.


def lcg(x):
    return (x * 1103515245 + 12345) % 2147483648


# Random sets, pops, deletes and setdefaults on keys 0..399
d = {}
x = 1
for i in range(600):
    x = lcg(x)
    k = x % 400
    op = x % 7
    if op < 4:
        d[k] = i
    elif op == 4:
        d.pop(k, None)
    elif op == 5:
        if k in d:
            del d[k]
    else:
        d.setdefault(k, -i)
print(len(d), sum(d), sum(d.values()))
print(list(d.items())[:6], list(d)[-4:])
print(all(d[k] == v for k, v in d.items()), 400 in d, d.get(401, 'none'))

# String keys: equal strings made in different ways
s = {}
for i in range(300):
    s['k' + str(i)] = i
print(len(s), s['k299'], s['k' + '1' + '0'], 'k300' in s, s.get('nope', 'missing'))

# Tuple keys
t = {(i, i % 3): i for i in range(100)}
print(t[(42, 0)], (42, 1) in t, len(t), t.get((99, 0)))

# True and 1 are one key
b = {i: i for i in range(50)}
b[True] = 'true'
print(b[1], len(b), b[True])

# clear(), then the same dict again
b.clear()
for i in range(40):
    b[i] = -i
print(len(b), b[39], 0 in b, 40 in b)

# copy() and update()
c = s.copy()
c.update({'k5': 'five', 'new': 1})
print(c['k5'], c['new'], len(c), s['k5'], 'new' in s)

# More big dicts at once than there are indexes
many = [{j * 7 + i: j for j in range(40)} for i in range(8)]
print([m[7 * 39 + i] for i, m in enumerate(many)])
print([sum(m) for m in many])

# Deleting from the middle keeps the order; a key set again goes last
o = {i: i for i in range(64)}
for i in range(0, 64, 3):
    del o[i]
o[0] = 'again'
print(list(o)[:6], list(o)[-3:], o[1], 63 in o, 0 in o, len(o))

# A dict as big as the others, compared with ==
p = {}
for k in o:
    p[k] = o[k]
print(p == o, p != o, len(p))
