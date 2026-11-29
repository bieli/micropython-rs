# Comprehensions with several `for` and `if` clauses, as CPython runs them
# (the inner loops nest; each `if` filters before the clauses after it)

print([(x, y) for x in range(2) for y in range(3)])
print([x for x in range(20) if x % 2 if x % 3])
print([(x, y) for x in range(5) if x % 2 for y in range(x) if y])
print([x * 10 + y for x in range(3) for y in range(x)])          # inner uses outer
print(sum(1 for y in range(3) for x in range(4)))                 # generator argument
print({x: y for x in range(3) for y in 'ab'})                     # later pairs win
print({(x, y): x * y for x in range(1, 3) for y in range(1, 3) if x != y})
print([a + b + c for a in 'xy' for b in 'pq' for c in '12'])
print([(i, j, k, l) for i in range(2) for j in range(2) for k in range(1) for l in range(2) if i + j + l == 2])

# Tuple targets in every clause
pairs = [(1, 'a'), (2, 'b')]
print([(n, s, m) for n, s in pairs for m, _ in pairs if n <= m])

# Empty iterables anywhere
print([x for x in [] for y in range(3)], [x for x in range(3) for y in []])

# Short-circuit: a later `if` isn't evaluated when an earlier one failed
seen = []
def check(v):
    seen.append(v)
    return True
print([x for x in range(6) if x % 3 == 0 if check(x)], seen)

# Nested comprehensions inside a multi-clause one
print([[y for y in range(x)] for x in range(3) for _ in range(2)])
print([sum(y for y in range(x)) for x in range(5) if x for z in [0] if x % 2])

# Loop variables don't leak, even when two clauses reuse a name
x = 'kept'
y = 'kept too'
print([x for x in range(2) for x in 'ab'], x, y)
r = [(x, y) for x in range(2) for y in range(2)]
print(x, y, len(r))

# Inside a function, with the function's locals
def grid(n, m, skip):
    return [(i, j) for i in range(n) if i != skip for j in range(m) if (i + j) % 2 == 0]
print(grid(3, 3, 1))

# Strings, dict items and conditions using both variables
words = ['ab', 'cde', 'f']
print([c.upper() for w in words if len(w) > 1 for c in w if c != 'd'])
d = {'a': [1, 2], 'b': [3]}
print(sorted(k + str(v) for k, vs in d.items() for v in vs))
print([x + y for x in range(4) for y in range(4) if x < y if (x + y) % 2])
