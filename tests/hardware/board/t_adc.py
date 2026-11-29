# ADC: readings in range, the reference voltage
from machine import ADC, Pin

try:
    vref = adc_vref()
    check('adc_vref()', 900 <= vref <= 3700, '%d mV' % vref)
    for p in ADC_PINS[:2]:
        u = ADC(Pin(p)).read_u16()
        mv = adc_mv(p, 16)
        check('ADC(Pin(%d)) read_u16 and mV in range' % p, 0 <= u <= 65535 and 0 <= mv <= 3700, '%d, %d mV' % (u, mv))
except Exception as e:
    done('adc', e)
