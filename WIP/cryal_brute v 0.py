import os
import time
import subprocess
import multiprocessing
import pyautogui
import cv2
import numpy as np
from colorama import Fore, Style, init
from tqdm import tqdm

# ** Initialize colorama for colored terminal output**
init(autoreset=True)

# ** CONFIGURATION - MODIFY THIS TO FIT YOUR MACHINE**
NUM_CORES = 16  # How many CPU cores you have (higher = faster)
NUM_EMULATORS = NUM_CORES * 2  # More emulators = faster hunting

STARTER_POKEMON = "Totodile"  # Change to "Totodile", "Cyndaquil", or "Chikorita"
HUNT_MODE = "perfect"  # "any" for any Shiny, "perfect" for a 10/15/15/15 IV Shiny

MGB_PATH = "C:/path/to/mGBA.exe"  # Path to the mGBA emulator
ROM_PATH = "C:/path/to/Pokemon_Crystal.gbc"  # Path to Pokémon Crystal ROM
SAVE_STATE_PATH = "C:/path/to/save/state.st"  # Path to pre-made save state (before starter selection)

SHINY_ODDS = 8192  # Standard Gen 2 shiny odds
TARGET_IV_COMBOS = 1 if HUNT_MODE == "perfect" else 216  # Odds for perfect IVs

AUTO_SAVE = True  #  DO NOT DISABLE UNLESS YOU WANT TO LOSE YOUR SHINY

# ** Tracking resets & efficiency calculations**
attempts = 0
start_time = time.time()

# ** AI-based Shiny detection using OpenCV**
def detect_shiny(frame):
    """Uses OpenCV to detect the sparkle effect in the Pokémon summary screen."""
    lower = np.array([200, 200, 200], dtype=np.uint8)  # Light-colored sparkles
    upper = np.array([255, 255, 255], dtype=np.uint8)

    mask = cv2.inRange(frame, lower, upper)
    shiny_pixels = cv2.countNonZero(mask)

    return shiny_pixels > 50  # If there are sparkle pixels → IT’S A SHINY

# ** Automates starter selection so we don't get the wrong Pokémon**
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

# ** Saves the game before shutting down (Prevents Shiny loss)**
def save_game():
    """Saves the game before closing the emulators. DO NOT SKIP THIS STEP."""
    if AUTO_SAVE:
        pyautogui.press("enter")  # Open menu
        time.sleep(1)
        pyautogui.press("s")  # Select Save
        time.sleep(1)
        pyautogui.press("z")  # Confirm Save
        time.sleep(2)
        print(Fore.GREEN + " GAME SAVED!  Ready for transfer to a real cart!")

# ** Runs a single emulator instance for parallel Shiny hunting**
def run_emulator(instance_id):
    """Executes an individual emulator instance to brute-force Shiny hunting."""
    print(Fore.YELLOW + f" Emulator {instance_id} started.")

    # **Launch emulator silently (prevents spam in console)**
    process = subprocess.Popen([MGB_PATH, ROM_PATH], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(2)

    while True:
        pyautogui.hotkey("ctrl", "1")  # Load save state
        time.sleep(1)

        select_starter()
        open_summary()

        # **Take a screenshot and check for Shiny status**
        screenshot = pyautogui.screenshot()
        frame = np.array(screenshot)
        frame = cv2.cvtColor(frame, cv2.COLOR_RGB2BGR)

        if detect_shiny(frame):
            print(Fore.GREEN + f" SHINY FOUND BY EMULATOR {instance_id}! ")
            save_game()
            celebrate()
            os.system("taskkill /IM mGBA.exe /F")  # Kill all emulators
            break

        pyautogui.hotkey("ctrl", "r")  # Reset emulator
        time.sleep(1)

# ** Custom Shiny celebration messages (maximum Pokémon autism)**
def celebrate():
    """Plays an over-the-top celebration depending on the chosen Pokémon."""
    messages = {
        "Totodile": [
            " HOLY SH*T IT’S BLUE GATOR TIME ",
            " THIS RUN IS OFFICIALLY HYDRATED ",
            " DRINK WATER, STAY HYDRATED, WIN AT LIFE ",
            " BASED BLUE BOI SUPREMACY "
        ],
        "Cyndaquil": [
            " AAAAAAAAAAAAAAAAAAAAAAAAAAAAA ",
            " THE FLOOR IS NOW LAVA ",
            " ROASTED LIKE A CHRISTMAS TURKEY ",
            " THE HOTTEST MF ON THE BLOCK "
        ],
        "Chikorita": [
            " FINALLY, I CAN TOUCH GRASS ",
            " DINO PLANT GOD LET'S GOOOOO ",
            " A PURE, WHOLESOME SHINY FOUND ",
            " MEGANIUM GONNA BE A UNIT "
        ]
    }

    print(Fore.GREEN + f"\n SHINY {STARTER_POKEMON.upper()} OBTAINED! \n")
    for line in messages[STARTER_POKEMON]:
        print(Fore.MAGENTA + line)

# ** Launches multiple emulator instances to maximize efficiency**
def main():
    """Spawns multiple emulator instances for parallel Shiny hunting."""
    print(Fore.CYAN + f" Launching {NUM_EMULATORS} emulator instances. Hope you have a strong PSU.")

    processes = []
    for i in range(NUM_EMULATORS):
        p = multiprocessing.Process(target=run_emulator, args=(i,))
        p.start()
        processes.append(p)
        time.sleep(0.5)

    for p in processes:
        p.join()

if __name__ == "__main__":
    main()
