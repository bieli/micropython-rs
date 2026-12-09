# property: @property, @x.setter, property(get), read-only and unreadable ones, inherited and overridden
class Sensor:
    scale = 2
    def __init__(self, raw):
        self._raw = raw
        self.reads = 0
    @property
    def value(self):
        self.reads += 1
        return self._raw * self.scale
    @value.setter
    def value(self, v):
        self._raw = v // self.scale
    @property
    def name(self):
        return 'sensor'
    def _get_unit(self):
        return 'mV'
    unit = property(_get_unit)
    @property
    def handler(self):
        return lambda x: x + 1

s = Sensor(21)
print(s.value, s.reads)
s.value = 100
print(s._raw, s.value, s.reads)
s.value += 10
print(s.value)
print(s.unit, s.name, s.handler(4))
try:
    s.name = 'x'
except AttributeError:
    print('read-only')
print(type(Sensor.value).__name__, Sensor.value.fget is not None, Sensor.unit.fset)
print(hasattr(s, 'value'), getattr(s, 'unit'))
class Sub(Sensor):
    @property
    def name(self):
        return 'sub'
t = Sub(1)
print(t.name, t.value)
p = property()
class E:
    x = p
try:
    E().x
except AttributeError:
    print('unreadable')
print(isinstance(Sensor.value, property))
