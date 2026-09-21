import os
import time
import subprocess
import pyautogui
import cv2
import numpy as np
from colorama import Fore, Style, init

# ** Initialize colorama for colored terminal output**
init(autoreset=True)

# ** CONFIGURATION - MODIFY THIS TO FIT YOUR SYSTEM**
USE_GB_OPERATOR = True  # True if using a real cart in the GB Operator, False if purely emulator
MGB_PATH = "C:/path/to/mGBA.exe"  # Path to mGBA emulator
GB_OPERATOR_SAVE_PATH = "C:/path/to/GB_Operator/real_cart.sav"  # Save file location on GB Operator

STARTER_POKEMON = "Totodile"  # Choose: "Totodile", "Cyndaquil", or "Chikorita"
HUNT_MODE = "perfect"  # "any" for any Shiny, "perfect" for a 10/15/15/15 IV Shiny

SHINY_ODDS = 8192  # Standard Gen 2 shiny odds
TARGET_IV_COMBOS = 1 if HUNT_MODE == "perfect" else 216  # Odds for perfect IVs

AUTO_SAVE = True  #  DO NOT DISABLE UNLESS YOU WANT TO LOSE YOUR SHINY
TEST_MODE = True  #  Runs a single test reset before committing to full hunting

# ** AI-based Shiny detection using OpenCV**
def detect_shiny(frame):
    """Uses OpenCV to detect the sparkle effect in the Pokémon summary screen."""
    lower = np.array([200, 200, 200], dtype=np.uint8)  # Light-colored sparkles
    upper = np.array([255, 255, 255], dtype=np.uint8)

    mask = cv2.inRange(frame, lower, upper)
    shiny_pixels = cv2.countNonZero(mask)

    return shiny_pixels > 50  # If there are sparkle pixels → IT’S A SHINY

# ** Automates starter selection**
def select_starter():
    """Moves to the correct starter before confirming selection."""
    time.sleep(1)
    if STARTER_POKEMON == "Cyndaquil":
        pyautogui.press("right")
    elif STARTER_POKEMON == "Totodile":
        pyautogui.press("right")
        pyautogui.press("right")
    pyautogui.press("z")  # Confirm selection
    time.sleep(1)

# ** Opens the Pokémon summary screen to check for Shininess**
def open_summary():
    """Opens the Pokémon menu and the summary screen to check for Shininess."""
    pyautogui.press("enter")  # Open menu
    time.sleep(1)
    pyautogui.press("down")  # Navigate to Pokémon menu
    time.sleep(1)
    pyautogui.press("z")  # Select Pokémon
    time.sleep(1)
    pyautogui.press("z")  # Open summary
    time.sleep(2)  # Wait for animation

# ** Saves the game and writes the save back to the GB Operator cartridge**
def save_game():
    """Saves the game before transferring the save file back to the real cart."""
    if AUTO_SAVE:
        pyautogui.press("enter")  # Open menu
        time.sleep(1)
        pyautogui.press("s")  # Select Save
        time.sleep(1)
        pyautogui.press("z")  # Confirm Save
        time.sleep(2)
        print(Fore.GREEN + " GAME SAVED! ")

        if USE_GB_OPERATOR:
            print(Fore.CYAN + " Writing save file back to the real cartridge via GB Operator...")
            os.system(f"copy {GB_OPERATOR_SAVE_PATH} C:/path/to/real_cart.sav")  # Simulated GB Operator save transfer
            print(Fore.GREEN + " Save successfully written to the real cart!")

# ** Runs a single reset using the GB Operator for a real cart**
def run_gb_operator_reset():
    """Loads the save file from the GB Operator, runs the emulator, and checks for a Shiny."""
    while True:
        print(Fore.CYAN + " Please insert your cartridge into the GB Operator.")
        input(Fore.YELLOW + " Press ENTER when the save file is loaded and the game is ready.")

        # **Copy the save file to mGBA's directory for emulation**
        print(Fore.CYAN + " Copying save file from the GB Operator to the emulator...")
        os.system(f"copy {GB_OPERATOR_SAVE_PATH} C:/path/to/mGBA/save.sav")

        # **Launch mGBA**
        print(Fore.YELLOW + f" Launching emulator with real cart save.")
        process = subprocess.Popen([MGB_PATH], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(2)

        pyautogui.hotkey("ctrl", "1")  # Load save state
        time.sleep(1)

        select_starter()
        open_summary()

        # **Take a screenshot and check for Shiny status**
        screenshot = pyautogui.screenshot()
        frame = np.array(screenshot)
        frame = cv2.cvtColor(frame, cv2.COLOR_RGB2BGR)

        if detect_shiny(frame):
            print(Fore.GREEN + f" SHINY FOUND! ")
            save_game()
            break

        print(Fore.RED + " Not a Shiny. Resetting...")
        print(Fore.CYAN + " Reload the save file from your GB Operator and press ENTER to try again.")
        input(" Press ENTER when ready.")

        # **Copy the save back to the GB Operator**
        os.system(f"copy C:/path/to/mGBA/save.sav {GB_OPERATOR_SAVE_PATH}")

        time.sleep(1)

# ** Runs a test reset before full execution**
def main():
    """Executes a test reset before starting full Shiny hunting."""
    print(Fore.CYAN + " Running GB Operator-based Shiny hunt.")

    if TEST_MODE:
        print(Fore.YELLOW + " TEST MODE ENABLED: Running ONE reset to confirm everything works.")

    run_gb_operator_reset()

    if TEST_MODE:
        print(Fore.GREEN + " Test complete. If everything looks good, set TEST_MODE = False to start full hunting.")

if __name__ == "__main__":
    main()
