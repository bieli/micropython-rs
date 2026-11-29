# PWM: set, read back, stop; on the MG24 also measured (its ADC reads any pin)
from machine import PWM, Pin

try:
    out = PWM(Pin(PIN), freq=1000, duty_u16=16384)
    check('PWM(Pin(%d)) freq read back' % PIN, out.freq() == 1000, str(out.freq()))
    check('PWM duty_u16 read back', abs(out.duty_u16() - 16384) <= 64, str(out.duty_u16()))
    out.duty_u16(49152)
    if CHIP == 'mg24':
        mv, ref = adc_mv(PIN, 512), adc_vref()
        check('PWM 75 % measured by the ADC', abs(mv * 100 // ref - 75) <= 4, '%d of %d mV' % (mv, ref))
    out.deinit()
    check('PWM deinit()', True)
except Exception as e:
    done('pwm', e)
