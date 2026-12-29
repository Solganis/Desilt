"""Exercise the real shell's registered items on a private session bus."""

import os
import re
import subprocess
import sys
import time
from contextlib import ExitStack, contextmanager
from pathlib import Path

import dbus

WATCHER = "org.kde.StatusNotifierWatcher"
ITEM = "org.kde.StatusNotifierItem"
PORTAL = "org.freedesktop.portal.Desktop"
ROOT = "/org/freedesktop/portal/desktop"
SHORTCUTS = "org.freedesktop.portal.GlobalShortcuts"


def wait(description, probe, process=None):
    deadline = time.monotonic() + 40
    last_error = None
    while time.monotonic() < deadline:
        if process and process.poll() is not None:
            raise RuntimeError(f"Desilt exited with {process.returncode} while waiting for {description}")
        try:
            if result := probe():
                print(f"OK: {description}")
                return result
        except dbus.DBusException as error:
            last_error = error
        time.sleep(0.2)
    raise TimeoutError(description) from last_error


@contextmanager
def running(command, **options):
    with subprocess.Popen(command, **options) as process:
        try:
            yield process
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()


def registered_item(bus, watcher, pid):
    daemon = dbus.Interface(bus.get_object(dbus.BUS_DAEMON_NAME, dbus.BUS_DAEMON_PATH), dbus.BUS_DAEMON_IFACE)
    for address in watcher.Get(WATCHER, "RegisteredStatusNotifierItems"):
        service, _, path = address.partition("/")
        service = service.removesuffix("@")
        if daemon.GetConnectionUnixProcessID(service) != pid:
            continue
        proxy = bus.get_object(service, "/" + (path or "StatusNotifierItem"))
        properties = dbus.Interface(proxy, dbus.PROPERTIES_IFACE)
        if properties.Get(ITEM, "Id") == "desilt" and properties.Get(ITEM, "IconPixmap", byte_arrays=True):
            menu = bus.get_object(service, properties.Get(ITEM, "Menu"))
            return dbus.Interface(proxy, ITEM), dbus.Interface(menu, "com.canonical.dbusmenu")
    return None


def x11(process, item, toggle):
    search = ["xdotool", "search", "--all", "--onlyvisible", "--pid", str(process.pid), "--name", "^Desilt$"]

    def find_window():
        result = subprocess.run(search, capture_output=True, check=False)
        if result.returncode == 1 and not result.stderr:
            return None
        result.check_returncode()
        return result.stdout.strip()

    window = wait("Desilt mapped", find_window, process)

    def mapped():
        info = subprocess.check_output(["xwininfo", "-id", window.decode()], text=True)
        match = re.search(r"Map State:\s+(\w+)", info)
        if not match or match[1].lower() not in {"isviewable", "isunmapped", "isunviewable"}:
            raise RuntimeError(f"Unexpected X11 state of window {window!r}")
        return match[1].lower() == "isviewable"

    def focused():
        active = subprocess.run(["xdotool", "getactivewindow"], capture_output=True, check=False)
        focus = subprocess.run(["xdotool", "getwindowfocus"], capture_output=True, check=False)
        return mapped() and window == active.stdout.strip() == focus.stdout.strip()

    # Dismiss the startup overview before the first user interaction.
    if os.environ["XDG_CURRENT_DESKTOP"] == "GNOME":
        subprocess.run(["xdotool", "key", "Escape"], check=True)
    subprocess.run(["xdotool", "windowactivate", "--sync", window.decode()], check=True, timeout=10)
    wait("initial focus", focused, process)
    toggle()
    wait("tray menu hid Desilt", lambda: not mapped(), process)
    item.Activate(0, 0)
    wait("tray activation remapped Desilt", mapped, process)
    try:
        wait("tray activation restored focus", focused, process)
    except TimeoutError:
        subprocess.run(["xdotool", "getactivewindow", "getwindowname"], check=False)
        subprocess.run(["xprop", "-root", "_NET_ACTIVE_WINDOW", "_NET_CLIENT_LIST"], check=False)
        raise
    for description, condition in [("hide", lambda: not mapped()), ("restore focus", focused)]:
        subprocess.run(["xdotool", "key", "--clearmodifiers", "--delay", "80", "ctrl+shift+F9"], check=True)
        wait(f"Ctrl+Shift+F9: {description}", condition, process)


def monitor_shortcuts(stack, bus):
    desktop = bus.get_object(PORTAL, ROOT)
    interfaces = desktop.Introspect(dbus_interface=dbus.INTROSPECTABLE_IFACE)
    if SHORTCUTS not in interfaces:
        return None
    daemon = dbus.Interface(bus.get_object(dbus.BUS_DAEMON_NAME, dbus.BUS_DAEMON_PATH), dbus.BUS_DAEMON_IFACE)
    calls = Path.home() / "portal.calls"
    monitor = stack.enter_context(
        running(
            [
                "stdbuf",
                "-oL",
                "dbus-monitor",
                "--session",
                f"type='method_call',path='{ROOT}',interface='{SHORTCUTS}',member='BindShortcuts'",
            ],
            stdout=stack.enter_context(calls.open("w")),
        )
    )
    wait("portal monitor ready", lambda: "NameAcquired" in calls.read_text(), monitor)

    def requested(pid):
        for call in reversed(calls.read_text().split("method call ")[1:]):
            sender = re.search(r"sender=(:[\d.]+) ", call)
            binding = re.search(r'struct\s*\{\s*string "show-desilt"\s+array\s*\[([^\]]*)\]', call)
            if not sender or not binding:
                continue
            trigger = r'dict entry\(\s*string "preferred_trigger"\s+variant\s+string "CTRL\+SHIFT\+F9"\s*\)'
            if re.search(trigger, binding[1]) and daemon.GetConnectionUnixProcessID(sender[1]) == pid:
                return True
        return False

    return requested


def main():
    wayland = os.environ["XDG_SESSION_TYPE"] == "wayland"
    bus = dbus.SessionBus()
    wait("desktop watcher", lambda: bus.name_has_owner(WATCHER))
    watcher = dbus.Interface(bus.get_object(WATCHER, "/StatusNotifierWatcher"), dbus.PROPERTIES_IFACE)
    wait("desktop tray host", lambda: watcher.Get(WATCHER, "IsStatusNotifierHostRegistered"))
    with ExitStack() as stack:
        environment = os.environ.copy()
        trace = Path.home() / "wayland.log"
        requested = None
        expected = "in the tray, holding Ctrl+Shift+F9"
        if wayland:
            requested = monitor_shortcuts(stack, bus)
            environment.pop("DISPLAY")
            expected = "in the tray, Global shortcut unavailable"
        command = [sys.argv[1], "--rules", str(Path.home() / "test.ini")]
        if requested is None:
            report = subprocess.check_output([*command, "--smoke", "30"], env=environment, text=True, timeout=45)
            print(report)
            if expected not in report.splitlines():
                raise RuntimeError(f"Expected Desilt to report {expected!r}")
        if wayland:
            environment["WAYLAND_DEBUG"] = "client"
        stderr = stack.enter_context(trace.open("w")) if wayland else None
        process = stack.enter_context(running(command, env=environment, stderr=stderr))
        item, menu = wait("Desilt tray icon", lambda: registered_item(bus, watcher, process.pid), process)
        _, layout = menu.GetLayout(0, 1, ["label"])
        actions = {properties["label"]: number for number, properties, _ in layout[2]}

        def click(label):
            menu.Event(actions[label], "clicked", dbus.Int32(0), 0)

        if wayland:
            wait(
                "Wayland window configured",
                lambda: "xdg_surface" in trace.read_text() and ".ack_configure(" in trace.read_text(),
                process,
            )
            if requested is not None:
                wait("Desilt shortcut portal request", lambda: requested(process.pid), process)
            # A marker proves token forwarding, not that the compositor grants focus.
            item.ProvideXdgActivationToken("desilt-ci")
            click("Show Desilt")
            wait("Wayland activation request", lambda: '.activate("desilt-ci",' in trace.read_text(), process)
        else:
            x11(process, item, lambda: click("Show / Hide"))
        click("Quit")
        if process.wait(timeout=15) != 0:
            raise RuntimeError(f"Tray quit returned {process.returncode}")
        print("OK: tray quit")


if __name__ == "__main__":
    main()
