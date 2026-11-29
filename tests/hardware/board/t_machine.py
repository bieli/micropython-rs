# machine: frequency, IDs, reset cause, lscpu, a native speed test
import machine

try:
    f = machine.freq()
    check('machine.freq()', f >= 16000000, '%d Hz' % f)
    uid = machine.unique_id()
    check('machine.unique_id()', len(uid) >= 6 and uid != bytes(len(uid)), '%d bytes' % len(uid))
    causes = (machine.PWRON_RESET, machine.HARD_RESET, machine.WDT_RESET, machine.DEEPSLEEP_RESET, machine.SOFT_RESET)
    check('machine.reset_cause()', machine.reset_cause() in causes, str(machine.reset_cause()))
except Exception as e:
    done('facts', e)

try:
    info = machine.lscpu()
    missing = [k for k in ('Architecture', 'Model name', 'CPU MHz', 'Firmware', 'Commit', 'Stack size',
                           'Python heap size') if k not in info]
    check('lscpu() has the usual keys', not missing, 'missing %s' % missing)
    check('lscpu() Commit matches #@version', info.get('Commit') == COMMIT, '%s, %s' % (info.get('Commit'), COMMIT))
    check('lscpu() CPU MHz matches freq()', info['CPU MHz'] * 1000000 == machine.freq(), str(info['CPU MHz']))
    check('lscpu() heap', info['Python heap size'] > 8000 and 0 < info['Python heap free'] <= info['Python heap size'],
          '%s of %s' % (info['Python heap free'], info['Python heap size']))
except Exception as e:
    done('lscpu', e)

try:
    n = cpu_bench('i32_add')
    check('cpu_bench(i32_add)', n > 1000000, '%d per s' % n)
except Exception as e:
    done('bench', e)
