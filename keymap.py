import keyboard
import win32api
import json
from colorama import Fore, Style, init

# Initialize Colorama for colored output
init(autoreset=True)

# Stores detected mappings
detected_keys = {}

def detect_key(button_name, default_mapping, expected_key):
    """Prompts the user to press a key, capturing both the name and scan code."""
    print(f"{Fore.CYAN} Press the key that corresponds to {Fore.YELLOW}**{button_name}** {Fore.RESET}(Default: {default_mapping}, Expected: {expected_key})...")

    while True:
        event = keyboard.read_event(suppress=True)

        if event.event_type == "down":  #  **Only react to key down event**
            key_name = event.name  # Captures key name

            # Handle special cases like "return" vs "enter"
            key_aliases = {"return": "enter", "backspace": "backspace", "esc": "escape"}
            key_name = key_aliases.get(key_name, key_name)

            try:
                scan_code = keyboard.key_to_scan_codes(key_name)[0]  # Get valid scan code
            except IndexError:
                print(f"{Fore.RED} Could not map {key_name} to a scan code. Please retry.")
                continue  # Retry without restarting function

            print(f"{Fore.GREEN} Detected: {key_name} (Scan Code: {scan_code})\n")
            return key_name, scan_code

def validate_twice():
    """Ensures all keys are verified twice for accuracy."""
    global detected_keys
    detected_keys.clear()

    print(f"\n{Fore.BLUE} **Validating Emulator Key Mappings**")
    print(f"{Fore.CYAN} Press each key as shown in your emulator's default settings.\n")

    # **Expected Default Mappings Based on Emulator**
    buttons = {
        "A Button (Confirm)": ("X", "X"),
        "B Button (Cancel)": ("Z", "Z"),
        "L Button": ("A", "A"),
        "R Button": ("S", "S"),
        "Start (Menu Open)": ("Return", "Enter"),
        "Select": ("Backspace", "Backspace"),
        "D-Pad Up": ("Up Arrow", "↑"),
        "D-Pad Down": ("Down Arrow", "↓"),
        "D-Pad Left": ("Left Arrow", "←"),
        "D-Pad Right": ("Right Arrow", "→"),
        "F1": ("F1", "F1"),
        "F2": ("F2", "F2")
    }

    first_attempt, second_attempt = {}, {}

    # **First Pass**
    print(f"{Fore.GREEN} **First Pass: Press Each Key Once**")
    for button_name, (default_mapping, expected_key) in buttons.items():
        first_attempt[button_name] = detect_key(button_name, default_mapping, expected_key)

    # **Second Pass**
    print(f"\n{Fore.YELLOW} **Second Pass: Press Each Key Again to Confirm**")
    for button_name, (default_mapping, expected_key) in buttons.items():
        second_attempt[button_name] = detect_key(button_name, default_mapping, expected_key)

    # **Compare Both Attempts**
    mismatches = [
        button_name for button_name in buttons.keys()
        if first_attempt[button_name] != second_attempt[button_name]
    ]

    if mismatches:
        print(f"\n{Fore.RED} **Mismatch Detected! The following keys did not match on both attempts:**")
        for mismatch in mismatches:
            print(f"   - {Fore.YELLOW}{mismatch}: First = {first_attempt[mismatch]}, Second = {second_attempt[mismatch]}")

        print(f"\n{Fore.CYAN} **Restarting Validation... Press the correct keys carefully!**")
        return validate_twice()  # Restart validation if there was an error

    # If all keys match, save results
    detected_keys = first_attempt

    # **Save to validated_keys.json AFTER successful validation**
    try:
        with open("validated_keys.json", "w") as f:
            json.dump(detected_keys, f, indent=4)
    except IOError as e:
        print(f"{Fore.RED} Failed to save key mappings! Error: {e}")
        exit(1)

    # **Display Final Key Mapping Results**
    print(f"\n{Fore.GREEN} **Final Emulator Key Mapping Validation Results**")
    for button_name, (key_name, scan_code) in detected_keys.items():
        print(f" {Fore.YELLOW}{button_name}: {Fore.CYAN}{key_name} {Fore.WHITE}(Scan Code: {scan_code})")

    print(f"\n{Fore.BLUE} **Validation Complete.** No changes were applied.")
    print(f"If anything looks wrong, check your emulator key bindings.")

# **Run the Validation Twice for Accuracy**
validate_twice()
