# Sets: literals, set(), comprehensions, operators, methods, in-place
# operators (the set itself changes), subsets, errors. Printed sorted where
# CPython's order would be a hash order.
s = {3, 1, 2, 3, 1}
print(sorted(s), len(s), 2 in s, 5 in s, 5 not in s)
print(set(), set([1, 1, 2]) == {1, 2}, set('hello') == {'h', 'e', 'l', 'o'}, bool(set()), bool(s))
print(type(s) == set, isinstance(s, set), isinstance([], set), isinstance(s, (list, set)))
e = {x * x for x in range(-3, 4) if x != 0}
print(sorted(e))
a, b = {1, 2, 3, 4}, {3, 4, 5}
print(sorted(a | b), sorted(a & b), sorted(a - b), sorted(a ^ b))
print(a <= a, {1} < a, a < a, a >= {1, 2}, a > a, {1, 2} == {2, 1}, {1} != {1})
print(sorted(a.union(b, [9])), sorted(a.intersection([3, 4, 7])), sorted(a.difference({1}, [2])), sorted(a.symmetric_difference([4, 6])))
print(a.issubset(range(10)), a.issuperset([1, 2]), a.isdisjoint({7, 8}), a.isdisjoint([4]))
t = set()
t.add(1)
t.add('x')
t.add((1, 2))
t.add(True)
print(len(t), (1, 2) in t, 'x' in t, True in t)
t.discard('nope')
t.remove('x')
try:
    t.remove('x')
except KeyError:
    print('KeyError remove')
u = {7}
print(u.pop(), u)
try:
    u.pop()
except KeyError:
    print('KeyError pop')
c = {1, 2}
alias = c
c |= {3}
c -= {1}
print(sorted(alias), alias is c)
c &= {2, 3, 9}
c ^= {3, 4}
print(sorted(c), sorted(alias))
d = {1, 2, 3}
d.intersection_update([2, 3, 4])
print(sorted(d))
d.difference_update({3})
print(sorted(d))
d.symmetric_difference_update([2, 5])
print(sorted(d))
d.update([1], (2,), 'a')
print(len(d))
f = d.copy()
f.add(99)
print(99 in d, 99 in f)
d.clear()
print(d, len(d))
try:
    {[1, 2]}
except TypeError:
    print('TypeError unhashable')
try:
    {{1}}
except TypeError:
    print('TypeError set in set')
try:
    s[0]
except TypeError:
    print('TypeError index')
try:
    s | [1]
except TypeError:
    print('TypeError | list')
print({}, type({}) == dict, {1: 2}, [{1}], {'k': {2}}, ({5},))
big = set(range(100))
print(len(big), 99 in big, 100 in big, len(big & set(range(50, 150))))
for p in {'/'}:
    print('one element', p)
print(sum({1, 2, 3}), max({4, 9, 2}), min({4, 9, 2}), sorted({'b', 'a'}))
words = 'the cat the dog'.split()
print(len(set(words)), sorted({w: 1 for w in words}), sorted({w[0] for w in words}))
