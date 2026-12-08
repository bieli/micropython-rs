# frozenset, and * / ** in list, tuple, set and dict displays.
# Sets are printed sorted (CPython's order is the hashes', ours insertion's),
# or of small ints in increasing order (the same in both).

# frozenset
e = frozenset()
f = frozenset([1, 2, 3, 1])
print(e, len(e), bool(e), type(e).__name__ if hasattr(type(e), '__name__') else '')
print(f, len(f), 2 in f, 5 in f, sorted(f))
print(frozenset('abca') == frozenset('cab'), frozenset({1, 2}) == {1, 2}, {1, 2} == frozenset([2, 1]))
print(frozenset(f) is f, frozenset({1}), set(f), type(set(f)) is set)
print(isinstance(f, frozenset), isinstance(f, set), isinstance({1}, frozenset))
print(f | {4}, f & {1, 2, 9}, f - {1}, f ^ {1, 7})
print({0} | f, type({0} | f) is set, type(f | {0}) is frozenset)
print(f.union([5]), f.intersection([1, 3]), f.difference([2]), f.symmetric_difference([3, 4]))
print(f.issubset([1, 2, 3, 4]), f.issuperset({1}), f.isdisjoint([7]), f.copy() == f)
print(frozenset({1}) < f, f <= f, f > {1, 2})
g = f
g |= {9}
print(g, f, g is f)
for name in ('add', 'remove', 'discard', 'pop', 'clear', 'update', 'difference_update'):
    print(name, hasattr(f, name))
# Hashable: dict keys and set elements, whatever the order of its elements
d = {frozenset([1, 2]): 'a', frozenset(): 'e'}
print(d[frozenset([2, 1])], d[frozenset()], frozenset([2, 1]) in d)
s = {frozenset([1, 2]), frozenset([2, 1]), frozenset([3])}
print(len(s), frozenset([1, 2]) in s)
print({(1, frozenset([2])): 1}[(1, frozenset([2]))])
try:
    {frozenset([1]): 1, {2}: 2}
except TypeError:
    print('TypeError: a set is unhashable')
try:
    frozenset([[1]])
except TypeError:
    print('TypeError: a list in a frozenset')
try:
    f[0]
except TypeError:
    print('TypeError: not subscriptable')
big = frozenset(range(40))
print(len(big), 39 in big, 40 in big, {big: 1}[frozenset(range(39, -1, -1))])
print(sorted(frozenset({'x', 'y'})), list(frozenset([4])), sum(frozenset([1, 2, 3])))
print(repr(frozenset([1, 2])), str(frozenset()), [frozenset([1])])

# * in displays
a = [1, 2]
t = (3, 4)
print([*a], [*a, *t], [0, *a, 5, *t, 6], [*'ab', *range(2)])
print((*a,), (*a, *t), (0, *a), type((*a, 9)) is tuple, (*(), ))
print({*a, *t, 1}, {*a}, {0, *a} == {0, 1, 2}, type({*a}) is set)
print([*{}], [*{'k': 1}], [*frozenset([7])], [*[]])
print([x for x in [*a, *a]], len([*a, *a, *a]))
# ** in dicts
d1 = {'a': 1, 'b': 2}
print({**d1}, {**d1, 'b': 3}, {'b': 3, **d1}, {**d1, **{'c': 4}, 'd': 5})
print({**{}}, {'x': 0, **d1, 'y': 9})
try:
    {**[1]}
except TypeError:
    print('TypeError: ** takes a mapping')
try:
    [*5]
except TypeError:
    print('TypeError: not iterable')
# a spread result is a new object
c = [*a]
c.append(9)
print(a, c)
# nested, and in calls and functions
def f2(*args):
    return [*args, *reversed(args)]
print(f2(1, 2), [*f2(*a)], {*f2(3)})
print([[*a], (*t,), {*a}][0], len([*range(100)]))
