# Operator methods: classes that behave like numbers and containers
# Prints what CPython prints.

class Vec:
    def __init__(self, x, y):
        self.x = x
        self.y = y

    def __repr__(self):
        return 'Vec(%d, %d)' % (self.x, self.y)

    def __add__(self, other):
        if isinstance(other, Vec):
            return Vec(self.x + other.x, self.y + other.y)
        return NotImplemented

    def __sub__(self, other):
        return Vec(self.x - other.x, self.y - other.y)

    def __mul__(self, k):
        return Vec(self.x * k, self.y * k)

    def __rmul__(self, k):
        return Vec(self.x * k, self.y * k)

    def __truediv__(self, k):
        return Vec(self.x // k, self.y // k)

    def __neg__(self):
        return Vec(-self.x, -self.y)

    def __abs__(self):
        return self.x * self.x + self.y * self.y

    def __eq__(self, other):
        return isinstance(other, Vec) and self.x == other.x and self.y == other.y

    def __lt__(self, other):
        return abs(self) < abs(other)

    def __bool__(self):
        return self.x != 0 or self.y != 0


a, b = Vec(1, 2), Vec(3, 4)
print(a + b, b - a, a * 3, 2 * a, b / 2, -a, abs(b))
print(a == Vec(1, 2), a != Vec(1, 2), a == b, a != b, a == 5, 5 == a)
print(a < b, b < a, b > a, a > b, sorted([b, a, Vec(0, 1)]), min(b, a), max([a, b]))
print(bool(Vec(0, 0)), bool(a), not Vec(0, 0), 'yes' if a else 'no', Vec(0, 0) or 'empty', a and 'both')
try:
    a + 1
except TypeError:
    print('TypeError a + 1')
try:
    a < 1
except (TypeError, AttributeError):
    print('error a < 1')
c = a
c += b
print(c, a, c is a)


class Counter:
    # In-place operators change the object itself
    def __init__(self):
        self.n = 0

    def __iadd__(self, k):
        self.n += k
        return self

    def __repr__(self):
        return 'Counter(%d)' % self.n


k = Counter()
same = k
k += 5
k += 2
print(k, same is k)


class Bits:
    def __init__(self, v):
        self.v = v

    def __and__(self, o):
        return Bits(self.v & o)

    def __or__(self, o):
        return Bits(self.v | o)

    def __xor__(self, o):
        return Bits(self.v ^ o)

    def __lshift__(self, n):
        return Bits(self.v << n)

    def __rshift__(self, n):
        return Bits(self.v >> n)

    def __invert__(self):
        return Bits(~self.v & 0xff)

    def __floordiv__(self, n):
        return Bits(self.v // n)

    def __mod__(self, n):
        return Bits(self.v % n)

    def __pow__(self, n):
        return Bits(self.v ** n)

    def __radd__(self, n):
        return Bits(self.v + n)

    def __rsub__(self, n):
        return Bits(n - self.v)


x = Bits(0b1010)
print([r.v for r in (x & 6, x | 1, x ^ 15, x << 2, x >> 1, ~x, x // 3, x % 4, x ** 2, 1 + x, 20 - x)])
x |= 0x80
print(x.v)


class Bag:
    # A container: len, in, [], del, iteration, truth from __len__
    def __init__(self, *items):
        self.items = list(items)

    def __len__(self):
        return len(self.items)

    def __contains__(self, v):
        return v in self.items

    def __getitem__(self, i):
        return self.items[i]

    def __setitem__(self, i, v):
        self.items[i] = v

    def __delitem__(self, i):
        del self.items[i]

    def __iter__(self):
        return iter(self.items)


bag = Bag(3, 1, 2)
print(len(bag), 2 in bag, 9 in bag, 9 not in bag, bag[0], bool(bag), bool(Bag()))
bag[1] = 10
del bag[0]
print(list(bag), [v * 2 for v in bag], sum(list(bag)), sorted(bag), tuple(bag), set(bag) == {10, 2})
for v in bag:
    print('item', v)


class Countdown:
    # An iterator: __iter__ returns itself, __next__ raises StopIteration
    def __init__(self, n):
        self.n = n

    def __iter__(self):
        return self

    def __next__(self):
        if self.n <= 0:
            raise StopIteration
        self.n -= 1
        return self.n + 1


print(list(Countdown(3)), [v for v in Countdown(2)], {v: v * v for v in Countdown(3)})
it = Countdown(2)
print(next(it), next(it), next(it, 'done'))
try:
    next(it)
except StopIteration:
    print('StopIteration')
it = iter(Countdown(2))
print(next(it), list(it))
total = 0
for v in Countdown(4):
    if v == 2:
        continue
    total += v
print(total)
a, b2 = Countdown(2)
print(a, b2)
print(list(iter([1, 2])), NotImplemented == NotImplemented)
