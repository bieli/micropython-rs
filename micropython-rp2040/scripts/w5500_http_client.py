import network
import urequests
import time
import machine
from machine import Pin
from machine import WDT

# WEBSERVICE_ADDRES = "http://192.168.100.1:8119/"
WEBSERVICE_ADDRES = "http://192.168.0.103:8119/"

# --- WATCHDOG TIMER (WDT) ---
# Set to 8000 milliseconds (8 seconds)
# From this call on, the Pico does a hard reset if wdt isn't fed for 8 s
wdt = WDT(timeout=8000)
print("Watchdog Timer (WDT) aktywny. Limit: 8000ms.")

led = Pin(25, Pin.OUT)
CNT = 0

def blink_status(repeats=3, speed=0.1):
    for _ in range(repeats):
        led.value(1)
        time.sleep(speed)
        led.value(0)
        time.sleep(speed)

def w5500_power_down(nic):
    try:
        if nic:
            print("Przełączanie W5500 w tryb Low Power...")
            nic.active(False)
    except Exception as e:
        print("Błąd podczas wyłączania interfejsu:", e)

    rst = machine.Pin(20, machine.Pin.OUT)
    rst.value(0)

    # KEY FIX: keep the pin's state during lightsleep
    # The internal pull-up is turned off: it used to wake the chip
    rst.init(machine.Pin.OUT, value=0, pull=None)

def w5500_power_up(nic):
    print("Budzenie układu sieciowego...")
    wdt.feed() # Feed before the network operations

    rst = machine.Pin(20, machine.Pin.OUT)
    rst.value(1)
    time.sleep(0.1)

    if nic is None:
        try:
            nic = network.WIZNET5K()
        except Exception as e:
            print("Krytyczny błąd inicjalizacji sprzętowej W5500:", e)
            return None

    try:
        nic.active(True)
    except Exception as e:
        print("Nie udało się aktywować interfejsu:", e)
        return nic

    print("Żądanie adresu z DHCP...")
    try:
        wdt.feed() # Feed before the DHCP request, which blocks
        nic.ifconfig("dhcp")

        if nic.isconnected():
            print("Połączono pomyślnie! IP:", nic.ifconfig())
            led.value(0)
            return nic
    except Exception as err:
        print("DHCP próba połączenia - błąd główny:", str(err))
        led.value(1)

        # A safe waiting loop that feeds the watchdog
        timeout = 10
        while timeout > 0:
            wdt.feed() # Feed inside the waiting loop
            if nic.isconnected():
                print("Połączono po opóźnieniu! IP:", nic.ifconfig())
                led.value(0)
                return nic

            print("Oczekiwanie na link/DHCP... Pozostało prób:", timeout)
            time.sleep(1)
            timeout -= 1

        print("Błąd połączenia DHCP w tym cyklu.")

    return nic

# First initialization of the network chip
nic = None
try:
    nic = network.WIZNET5K()
except Exception as e:
    print("Błąd inicjalizacji początkowej:", e)

# --- Main loop ---
while True:
    wdt.feed() # A new cycle: feed the dog
    nic = w5500_power_up(nic)

    if nic and nic.isconnected():
        response = None
        try:
            print("Wysyłanie zapytania GET...")
            wdt.feed() # Feed before the blocking I/O (the HTTP request)

            # Send the HTTP GET request
            response = urequests.get(WEBSERVICE_ADDRES + str(CNT))
            CNT += 1

            print("Status:", response.status_code)
            print("Dane:", response.text)
            blink_status(2, 0.05)

        except Exception as e:
            print("Błąd podczas zapytania HTTP (Serwer/DHCP leży):", e)
            blink_status(5, 0.08)

        finally:
            if response is not None:
                try:
                    response.close()
                    print("Połączenie HTTP zamknięte poprawnie.")
                except:
                    pass
    else:
        print("Pomiędzy cyklami: Brak połączenia sieciowego. Request HTTP pominięty.")

    # Turn the network off before sleeping
    w5500_power_down(nic)

    # Put the RP2040 to sleep
    print("Pico idzie spać na 5 sekund...\n")
    wdt.feed() # The last feed before sleeping (lightsleep freezes the WDT counter)

    try:
        machine.lightsleep(5000)
    except Exception as e:
        # Fallback to time.sleep if lightsleep fails.
        # Note: time.sleep(5) doesn't freeze the WDT, so it's split into feeds and short sleeps.
        for _ in range(5):
            wdt.feed()
            time.sleep(1)

    wdt.feed() # The first thing to do after waking up
