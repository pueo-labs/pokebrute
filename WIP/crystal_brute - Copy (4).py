import os
import time
import json
import subprocess
import multiprocessing
import pyautogui
import cv2
import numpy as np
import pytesseract
import psutil
import sys
import threading
import datetime
import logging
from colorama import Fore, Style, init
from tqdm import tqdm
import random

# ** Initialize colorama for colored terminal output**
init(autoreset=True)

# ** Logging Setup**
logging.basicConfig(
    format="%(asctime)s - %(levelname)s - %(message)s",
    level=logging.INFO,
    handlers=[
        logging.FileHandler("shiny_hunting.log", encoding="utf-8"),
        logging.StreamHandler(sys.stdout)
    ]
)

# ** Load Configuration from crystal_brute_config.json**
CONFIG_FILE = "crystal_brute_config.json"

if not os.path.exists(CONFIG_FILE):
    logging.error(" Configuration file not found! Ensure crystal_brute_config.json exists.")
    exit(1)

try:
    with open(CONFIG_FILE, "r", encoding="utf-8") as f:
        config = json.load(f)
except json.JSONDecodeError as e:
    logging.error(f" Error parsing JSON config: {e}")
    exit(1)

REQUIRED_PATHS = {
    "mGBA Emulator": config.get("mgba_path"),
    "Pokémon Crystal ROM": config.get("rom_path"),
    "Save State": config.get("save_state_path")
}

# **System Info**
NUM_CORES = psutil.cpu_count(logical=False)
TOTAL_RAM = psutil.virtual_memory().total / (1024 ** 3)

# **Test Mode & Dry Run Mode Handling**
TEST_MODE = config.get("test_mode", False)
TEST_EMULATORS = config.get("test_emulators", 2)
DRY_RUN = config.get("dry_run", False)

# **Emulator Count Handling**
num_emulators_config = config.get("num_emulators", "auto")
NUM_EMULATORS = (
    TEST_EMULATORS if TEST_MODE
    else (NUM_CORES * 2 if num_emulators_config == "auto" else int(num_emulators_config))
)

# **Other Configurable Settings**
FORCE_GPU_MODE = config.get("force_gpu_mode", "auto")
STARTER_POKEMON = config.get("starter_pokemon", "Totodile")  # "Totodile", "Cyndaquil", "Chikorita"
HUNT_MODE = config.get("hunt_mode", "perfect")  # "any" for any Shiny, "perfect" for 10/15/15/15 IV Shiny
MGB_PATH = config.get("mgba_path", "C:/Program Files/mGBA/mGBA.exe")
ROM_PATH = config.get("rom_path", "C:/Program Files/mGBA/Pokemon_Crystal.gbc")
SAVE_STATE_PATH = config.get("save_state_path", "C:/Program Files/mGBA/Pokemon_Crystal_Perfect.st")
AUTO_SAVE = config.get("auto_save", True)
CELEBRATIONS = config.get("celebrations", {})

# Lock for thread-safe logging (prevents file access conflicts)
log_lock = threading.Lock()
LOG_FILE = "shiny_hunt_log.txt"

def log_attempt(emulator_id, run_number, is_shiny, ivs):
    """Logs every run: timestamp, emulator ID, shiny status, and IVs. Safe for multi-instance logging."""
    timestamp = datetime.datetime.now().strftime("%Y-%m-%d %H:%M:%S")
    shiny_status = " YES! " if is_shiny else "Nope."
    ivs_str = "/".join(map(str, ivs))

    log_entry = f"[{timestamp}] Run #{run_number} | Emulator {emulator_id} | Shiny: {shiny_status} | IVs: {ivs_str}\n"

    with log_lock:
        with open(LOG_FILE, "a", encoding="utf-8") as f:
            f.write(log_entry)

    logging.info(log_entry.strip())  # Also log it to console

for desc, path in REQUIRED_PATHS.items():
    if not os.path.exists(path):
        logging.error(f" {desc} not found at: {path} (Check crystal_brute_config.json)")
        exit(1)

# ** Validate Paths**
for path, desc in [(MGB_PATH, "mGBA Emulator"), (ROM_PATH, "Pokémon Crystal ROM"), (SAVE_STATE_PATH, "Save State")]:
    if not os.path.exists(path):
        logging.warning(f" {desc} not found at: {path}")

# ** Detect Available GPU Acceleration**
def detect_gpu():
    cuda_available = cv2.cuda.getCudaEnabledDeviceCount() > 0
    opencl_available = cv2.ocl.haveOpenCL()

    if FORCE_GPU_MODE == "cuda" and cuda_available:
        return "cuda"
    elif FORCE_GPU_MODE == "opencl" and opencl_available:
        return "opencl"
    elif FORCE_GPU_MODE == "cpu":
        return "cpu"
    elif FORCE_GPU_MODE == "auto":
        if cuda_available:
            return "cuda"
        elif opencl_available:
            return "opencl"
    return "cpu"

GPU_MODE = detect_gpu()

if GPU_MODE == "cpu":
    logging.warning(" No GPU acceleration detected! Defaulting to CPU.")

# ** Display Detected Configurations**
logging.info(f"\n System Configuration Detected ")
logging.info(f" CPU Cores: {NUM_CORES}")
logging.info(f" RAM: {TOTAL_RAM:.2f} GB")
logging.info(f" AI Processing Mode: {GPU_MODE.upper()}")
logging.info(f" Emulator Instances: {NUM_EMULATORS} (Test Mode: {'Enabled' if TEST_MODE else 'Disabled'})")
logging.info(f" Dry Run Mode: {'Enabled' if DRY_RUN else 'Disabled'}\n")

# ** Save Game Function**
def save_game():
    """Saves the game before closing the emulators."""
    if AUTO_SAVE:
        pyautogui.press("enter")
        time.sleep(1)
        pyautogui.press("s")
        time.sleep(1)
        pyautogui.press("z")
        time.sleep(2)
        logging.info(" Game saved! Ready for transfer.")

# ** AI-based Shiny & IV Detection**
def detect_shiny_and_perfect_iv(frame):
    try:
        frame = cv2.cvtColor(frame, cv2.COLOR_RGB2GRAY)
        lower = np.array([200, 200, 200], dtype=np.uint8)
        upper = np.array([255, 255, 255], dtype=np.uint8)
        mask = cv2.inRange(frame, lower, upper)
        is_shiny = cv2.countNonZero(mask) > 50

        if not is_shiny:
            return False, False

        iv_region = frame[150:200, 200:300]
        ivs_text = pytesseract.image_to_string(iv_region, config="--psm 6")

        try:
            ivs = list(map(int, ivs_text.strip().split("/")))
        except ValueError:
            ivs = [0, 0, 0, 0]

        is_perfect = (ivs == [10, 15, 15, 15]) if HUNT_MODE == "perfect" else True
        return is_shiny, is_perfect

    except Exception as e:
        logging.error(f"Shiny detection failed: {e}")
        return False, False

def extract_ivs(frame):
    """Extract IV stats using OCR, scanning multiple regions to improve accuracy."""
    try:
        potential_regions = [
            frame[150:200, 200:300],  # Expected IV region
            frame[140:190, 190:290],  # Adjusted offset region
            frame[160:210, 210:310],  # Backup offset region
        ]

        for region in potential_regions:
            ivs_text = pytesseract.image_to_string(region, config="--psm 6").strip()
            ivs = list(map(int, ivs_text.split("/"))) if ivs_text else None
            if ivs and len(ivs) == 5:  # Valid IV format found
                return ivs

    except Exception as e:
        logging.error(f" IV Extraction Failed: {e}")

    return [0, 0, 0, 0, 0]  # Default IVs to avoid crashes

# ** Legendary Shiny Celebration Messages**
def celebrate(perfect=False):
    """Plays over-the-top celebration based on chosen Pokémon."""
    celebration_type = "perfect" if perfect else "shiny"
    messages = CELEBRATIONS.get(celebration_type, {}).get(STARTER_POKEMON, [" Default Celebration! "])

    logging.info(f" SHINY {STARTER_POKEMON.upper()} {'(PERFECT IV)' if perfect else ''} FOUND! ")
    for line in messages:
        logging.info(line)

def run_emulator(instance_id):
    """Runs an emulator instance, selects a Pokémon, checks if it's Shiny, and logs stats."""
    logging.info(f" Emulator {instance_id} started.")

    # Start mGBA Emulator
    process = subprocess.Popen([MGB_PATH, ROM_PATH], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(2)  # Allow emulator time to initialize

    runs = 0  # Track the number of runs

    with tqdm(total=8192, unit=" runs", desc=f"Emulator {instance_id}", dynamic_ncols=True) as pbar:
        while True:
            runs += 1
            pyautogui.hotkey("ctrl", "1")  # Load save state
            time.sleep(1)

            # Pokémon selection process
            pyautogui.press("x")  # Select Pokémon
            time.sleep(1)
            pyautogui.press("x")  # Confirm choice
            time.sleep(1)
            pyautogui.press("x")  # Confirm no nickname
            pyautogui.press("↓")  # Move to 'No'
            pyautogui.press("x")  # Confirm 'No'
            time.sleep(5)  # Wait for Elm's dialogue to finish

            # Open Pokémon menu
            pyautogui.press("enter")  # Open menu
            time.sleep(1)
            pyautogui.press("↑", presses=3)  # Navigate to Pokémon
            pyautogui.press("x")  # Select Pokémon
            time.sleep(1)
            pyautogui.press("x")  # Open Pokémon menu
            time.sleep(1)
            pyautogui.press("x")  # Open stats screen
            time.sleep(1)

            # Capture Pokémon stats screen and detect Shininess
            screenshot = pyautogui.screenshot()
            frame = np.array(screenshot)
            frame = cv2.cvtColor(frame, cv2.COLOR_RGB2BGR)
            is_shiny, _ = detect_shiny_and_perfect_iv(frame)

            # Navigate to IV screen
            pyautogui.press("→")  # Move to IV page
            time.sleep(0.5)
            pyautogui.press("→")  # Confirm move to IV page
            time.sleep(1)

            # Capture IV stats screen and extract IVs
            screenshot = pyautogui.screenshot()
            frame = np.array(screenshot)
            frame = cv2.cvtColor(frame, cv2.COLOR_RGB2BGR)
            ivs = extract_ivs(frame)

            # Log results
            try:
                log_attempt(instance_id, runs, is_shiny, ivs)
            except Exception as e:
                logging.error(f" Failed to log run #{runs} on Emulator {instance_id}: {e}")

            # If Shiny, celebrate and stop hunting
            if is_shiny:
                celebrate(perfect=(ivs == [10, 15, 15, 15]))
                save_game()
                break  # Stop the hunting loop for this emulator

            # Otherwise, soft reset and retry
            pbar.update(1)
            pyautogui.hotkey("ctrl", "r")  # Soft reset
            time.sleep(1.5)  # Added slight delay to avoid input buffering issues

# ** Launch Multiple Emulator Instances**
def main():
    """Launches multiple emulator instances and tracks runtime stats."""
    logging.info(f" Launching {NUM_EMULATORS} emulator instances...")

    processes = []
    start_time = time.time()
    total_runs = 0
    last_shiny = None

    try:
        # Start emulator instances
        for i in range(NUM_EMULATORS):
            p = multiprocessing.Process(target=run_emulator, args=(i,))
            p.start()
            processes.append(p)
            time.sleep(0.5)  # Staggered startup to prevent system overload

        # **Monitor Active Processes**
        for p in processes:
            p.join()

    except KeyboardInterrupt:
        logging.warning(" User interrupted! Terminating all emulator instances...")
        for p in processes:
            p.terminate()
        sys.exit(1)

    except Exception as e:
        logging.error(f" Unexpected error: {e}")
        for p in processes:
            p.terminate()
        sys.exit(1)

    # ** Calculate Runtime & Display Final Stats**
    end_time = time.time()
    runtime = end_time - start_time
    formatted_runtime = time.strftime("%H:%M:%S", time.gmtime(runtime))

    # **Count Total Runs** (Read from log file instead of relying on process exit codes)
    try:
        with open(LOG_FILE, "r", encoding="utf-8") as f:
            lines = f.readlines()
            total_runs = sum(1 for line in lines if "Run #" in line)  # Count all run entries

        # **Find Last Shiny Logged**
        for line in reversed(lines):
            if "Shiny:  YES! " in line:
                last_shiny = line.strip()
                break

    except FileNotFoundError:
        logging.warning(" No log file found. Assuming zero runs completed.")
        total_runs = 0

    # **Hunt Summary Report**
    logging.info(f"\n **HUNT SUMMARY** ")
    logging.info(f" Hunting for: {STARTER_POKEMON} | Mode: {HUNT_MODE.upper()}")
    logging.info(f" Total Runs: {total_runs}")
    logging.info(f"⏳ Runtime: {formatted_runtime}")
    logging.info(f" Emulators Used: {NUM_EMULATORS}")
    logging.info(f" RNG Status: {random.choice(CELEBRATIONS.get('rng_status', [' No hope left.']))}")

    if last_shiny:
        logging.info(f" Last Shiny: {last_shiny}")
    else:
        logging.info(f" Last Shiny: {random.choice(CELEBRATIONS.get('last_shiny', [' No Shiny yet.']))}")

    logging.info("\n Resetting... The grind never stops.")