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

# ** Load Configuration from crystal_brute_config.json**
CONFIG_FILE = "crystal_brute_config.json"

if not os.path.exists(CONFIG_FILE):
    logging.error(" Configuration file not found! Ensure crystal_brute_config.json exists.")
    exit(1)

with open(CONFIG_FILE, "r", encoding="utf-8") as f:
    config = json.load(f)

# **System Info**
NUM_CORES = psutil.cpu_count(logical=False)
TOTAL_RAM = psutil.virtual_memory().total / (1024 ** 3)

# **Load Config Variables with Defaults**
num_emulators_config = config.get("num_emulators", "auto")
NUM_EMULATORS = NUM_CORES * 2 if num_emulators_config == "auto" else int(num_emulators_config)

FORCE_GPU_MODE = config.get("force_gpu_mode", "auto")
STARTER_POKEMON = config.get("starter_pokemon", "Totodile")
HUNT_MODE = config.get("hunt_mode", "perfect")
MGB_PATH = config.get("mgba_path", "C:/path/to/mGBA.exe")
ROM_PATH = config.get("rom_path", "C:/path/to/Pokemon_Crystal.gbc")
SAVE_STATE_PATH = config.get("save_state_path", "C:/path/to/save/state.st")
AUTO_SAVE = config.get("auto_save", True)
CELEBRATIONS = config.get("celebrations", {})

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

logging.info(f" System Configuration Detected ")
logging.info(f" CPU Cores: {NUM_CORES}")
logging.info(f" RAM: {TOTAL_RAM:.2f} GB")
logging.info(f" AI Processing Mode: {GPU_MODE.upper()}")
logging.info(f" Emulator Instances: {NUM_EMULATORS}")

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
    logging.info(f" Launching {NUM_EMULATORS} emulator instances.")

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
