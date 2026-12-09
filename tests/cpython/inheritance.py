# Multiple inheritance: the method resolution order (C3), super() along it
# (a diamond's shared base runs once), mixins, isinstance, exception classes
# with a mixin, and bases that can't be ordered


class Base:
    def __init__(self):
        self.log = ['Base']
        super().__init__()

    def who(self):
        return 'Base'

    def chain(self):
        return ['Base']


class Left(Base):
    def __init__(self):
        super().__init__()
        self.log.append('Left')

    def who(self):
        return 'Left'

    def chain(self):
        return ['Left'] + super().chain()


class Right(Base):
    def __init__(self):
        super().__init__()
        self.log.append('Right')

    def who(self):
        return 'Right'

    def chain(self):
        return ['Right'] + super().chain()

    def only_right(self):
        return 'right only'


class Diamond(Left, Right):
    def __init__(self):
        super().__init__()
        self.log.append('Diamond')

    def chain(self):
        return ['Diamond'] + super().chain()


d = Diamond()
print(d.log, d.who(), d.chain(), d.only_right())
print(isinstance(d, Left), isinstance(d, Right), isinstance(d, Base), isinstance(Left(), Right))


class Swapped(Right, Left):
    pass


print(Swapped().who(), Swapped().chain(), Swapped().log)


# Mixins: methods and class attributes from several unrelated classes
class JsonMixin:
    kind = 'json'

    def dump(self):
        return '{' + ', '.join(['%r: %r' % (k, getattr(self, k)) for k in self.fields]) + '}'


class ReprMixin:
    def __repr__(self):
        return '<%s %s>' % (type(self).__name__, self.dump())


class Point(JsonMixin, ReprMixin):
    fields = ('x', 'y')

    def __init__(self, x, y):
        self.x = x
        self.y = y


p = Point(1, 2)
print(p, p.kind, repr(p), str(p))


class Point3(Point):
    fields = ('x', 'y', 'z')

    def __init__(self, x, y, z):
        super().__init__(x, y)
        self.z = z


print(Point3(1, 2, 3), isinstance(Point3(0, 0, 0), ReprMixin))


# Cooperative __init__ with keyword arguments passed along
class Named:
    def __init__(self, name='?', **rest):
        self.name = name
        super().__init__(**rest)


class Sized:
    def __init__(self, size=0, **rest):
        self.size = size
        super().__init__(**rest)


class Thing(Named, Sized):
    pass


t = Thing(name='box', size=3)
print(t.name, t.size, Thing().name, Thing(size=5).size)


# Class methods along the order
class A:
    @classmethod
    def make(cls):
        return ['A', cls.__name__]


class B(A):
    @classmethod
    def make(cls):
        return ['B'] + super().make()


class C(A):
    @classmethod
    def make(cls):
        return ['C'] + super().make()


class D(B, C):
    pass


print(D.make(), D().make())


# An exception class with a mixin
class Coded:
    code = 42


class SensorError(Coded, ValueError):
    pass


try:
    raise SensorError('no reading')
except ValueError as e:
    print('caught', type(e).__name__, e.args, isinstance(e, Coded))


# Properties from a mixin
class Celsius:
    @property
    def fahrenheit(self):
        return self.celsius * 9 / 5 + 32


class Probe(Celsius, Named):
    def __init__(self, c):
        super().__init__(name='probe')
        self.celsius = c


pr = Probe(100)
print(pr.fahrenheit, pr.name)


# Bases that can't be ordered, and a repeated base
try:
    class Bad(Base, Left):
        pass
    print('ordered')
except TypeError:
    print('TypeError: no consistent order')
try:
    class Twice(Base, Base):
        pass
    print('twice')
except TypeError:
    print('TypeError: duplicate base')


class WithObject(Left, object):
    pass


print(WithObject().who())
