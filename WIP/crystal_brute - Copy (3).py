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
        logging.FileHandler("shiny_hunting.log", encoding="utf-8"),  # Ensures log file uses UTF-8
        logging.StreamHandler(sys.stdout)  # Forces stdout to support UTF-8
    ]
)

# ** Validate Paths**
REQUIRED_PATHS = {
    "mGBA Emulator": MGB_PATH,
    "Pokémon Crystal ROM": ROM_PATH,
    "Save State": SAVE_STATE_PATH
}

for desc, path in REQUIRED_PATHS.items():
    if not os.path.exists(path):
        logging.error(f" {desc} not found at: {path} (Check crystal_brute_config.json)")
        exit(1)

# ** Load Configuration from crystal_brute_config.json**
CONFIG_FILE = "crystal_brute_config.json"

if not os.path.exists(CONFIG_FILE):
    logging.error(" Configuration file not found! Ensure crystal_brute_config.json exists.")
    exit(1)

# **Load JSON Config with UTF-8 Handling**
try:
    with open(CONFIG_FILE, "r", encoding="utf-8") as f:
        config = json.load(f)
except json.JSONDecodeError as e:
    logging.error(f" Error parsing JSON config: {e}")
    exit(1)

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

# ** Legendary Shiny Celebration Messages**
def celebrate(perfect=False):
    """Plays over-the-top celebration based on chosen Pokémon."""
    celebration_type = "perfect" if perfect else "shiny"
    messages = CELEBRATIONS.get(celebration_type, {}).get(STARTER_POKEMON, [" Default Celebration! "])

    logging.info(f" SHINY {STARTER_POKEMON.upper()} {'(PERFECT IV)' if perfect else ''} FOUND! ")
    for line in messages:
        logging.info(line)

# ** Emulator Management**
def run_emulator(instance_id):
    """Runs an emulator instance and resets until a perfect Shiny is found."""
    logging.info(f" Emulator {instance_id} started.")

    if DRY_RUN:
        logging.info(f" Dry Run Mode: Emulator {instance_id} will NOT be launched.")
        return

    if not os.path.exists(MGB_PATH) or not os.path.exists(ROM_PATH):
        logging.error(f" Emulator or ROM not found! Check your config paths.")
        return

    process = subprocess.Popen([MGB_PATH, ROM_PATH], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(2)

    resets = 0
    last_shiny = None

    with tqdm(total=8192, unit=" resets", desc=f"Emulator {instance_id}", dynamic_ncols=True) as pbar:
        while True:
            resets += 1
            pyautogui.hotkey("ctrl", "1")
            time.sleep(1)

            pyautogui.press("z")
            time.sleep(1)
            pyautogui.press("enter")
            time.sleep(1)
            pyautogui.press("down")
            time.sleep(1)
            pyautogui.press("z")
            time.sleep(2)

            screenshot = pyautogui.screenshot()
            frame = np.array(screenshot)
            frame = cv2.cvtColor(frame, cv2.COLOR_RGB2BGR)

            is_shiny, is_perfect = detect_shiny_and_perfect_iv(frame)
            if is_shiny:
                if is_perfect:
                    celebrate(perfect=True)
                    save_game()
                    os.system("taskkill /IM mGBA.exe /F")
                    break
                else:
                    celebrate(perfect=False)

            if resets % 500 == 0:
                logging.info(random.choice(CELEBRATIONS.get("rng_status", [" Resetting..."])))

            pbar.update(1)
            pyautogui.hotkey("ctrl", "r")
            time.sleep(1)

# ** Launch Multiple Emulator Instances**
def main():
    """Launches multiple emulator instances and tracks runtime stats."""
    logging.info(f" Launching {NUM_EMULATORS} emulator instances...")

    processes = []
    start_time = time.time()

    try:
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

    # **Count Resets from All Processes (if tracked)**
    total_resets = sum([p.exitcode or 0 for p in processes if p.exitcode is not None])

    logging.info(f"\n **HUNT SUMMARY** ")
    logging.info(f" Hunting for: {STARTER_POKEMON} | Mode: {HUNT_MODE.upper()}")
    logging.info(f" Total Resets: {total_resets}")
    logging.info(f"⏳ Runtime: {formatted_runtime}")
    logging.info(f" Emulators Used: {NUM_EMULATORS}")
    logging.info(f" RNG Status: {random.choice(CELEBRATIONS.get('rng_status', [' No hope left.']))}")

    if last_shiny:
        logging.info(f" Last Shiny: {last_shiny}")
    else:
        logging.info(f" Last Shiny: {random.choice(CELEBRATIONS.get('last_shiny', [' No Shiny yet.']))}")

    logging.info("\n Resetting... The grind never stops.")

if __name__ == "__main__":
    main()
