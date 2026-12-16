"""Juego de gato (tres en raya) contra la máquina, dentro de Proyector.

    python examples/gato.py [--nivel facil|normal|imposible]

El tablero es una imagen y cada casilla una acción: se juega con las teclas 1-9
o con los botones. Necesita Pillow. Termina con «Terminar», al borrar la
proyección o tras 15 minutos sin jugar.
"""

import argparse
import json
import os
import random
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

EXE = os.environ.get("PROYECTOR_EXE", "proyector")
PREFIX = "gato-"
# A new id each time: `wait` would take the answers to a deleted game with the
# same id as answers to this one.
ID = f"{PREFIX}{int(time.time())}"
LEVELS = ["facil", "normal", "imposible"]
LEVEL_NAMES = {"facil": "fácil", "normal": "normal", "imposible": "imposible"}
# How often the machine plays the best move instead of any move.
SKILL = {"facil": 0.25, "normal": 0.75, "imposible": 1.0}
IDLE_LIMIT = 15 * 60
LINES = [(0, 1, 2), (3, 4, 5), (6, 7, 8), (0, 3, 6), (1, 4, 7), (2, 5, 8), (0, 4, 8), (2, 4, 6)]
YOU, MACHINE = "X", "O"


class Gone(Exception):
    """The user deleted the game, or stopped playing."""


# --- Rules -----------------------------------------------------------------

def winning_line(board):
    for line in LINES:
        a, b, c = line
        if board[a] != " " and board[a] == board[b] == board[c]:
            return line
    return None


def free(board):
    return [i for i, cell in enumerate(board) if cell == " "]


def score(board, turn, depth=0):
    """Value for the machine with `turn` to move; quicker wins are worth more."""
    line = winning_line(board)
    if line:
        return 10 - depth if board[line[0]] == MACHINE else depth - 10
    if not free(board):
        return 0
    other = YOU if turn == MACHINE else MACHINE
    values = []
    for i in free(board):
        board[i] = turn
        values.append(score(board, other, depth + 1))
        board[i] = " "
    return max(values) if turn == MACHINE else min(values)


def machine_move(board, level):
    options = free(board)
    if random.random() >= SKILL[level]:
        return random.choice(options)
    if len(options) == 9:
        return random.choice([0, 2, 4, 6, 8])
    values = {}
    for i in options:
        board[i] = MACHINE
        values[i] = score(board, YOU)
        board[i] = " "
    best = max(values.values())
    return random.choice([i for i in options if values[i] == best])


# --- Board picture ---------------------------------------------------------

def draw(board, path, last=None):
    # The strip below the board is where the window puts its notices.
    size, cell, zoom, strip = 900, 300, 2, 180
    image = Image.new("RGB", (size * zoom, (size + strip) * zoom), "#110f0e")
    pen = ImageDraw.Draw(image)
    try:
        font = ImageFont.truetype("bahnschrift.ttf", 96 * zoom)
    except OSError:
        font = ImageFont.load_default(96 * zoom)
    line = winning_line(board)

    def stroke(a, b, width, color):
        a, b = [tuple(v * zoom for v in p) for p in (a, b)]
        pen.line([a, b], fill=color, width=width * zoom)
        for x, y in (a, b):
            r = width * zoom / 2
            pen.ellipse([x - r, y - r, x + r, y + r], fill=color)

    for k in (1, 2):
        stroke((k * cell, 30), (k * cell, size - 30), 10, "#4a423d")
        stroke((30, k * cell), (size - 30, k * cell), 10, "#4a423d")
    for i, mark in enumerate(board):
        x, y = (i % 3) * cell + cell // 2, (i // 3) * cell + cell // 2
        faded = line is not None and i not in line
        if i == last and not line:
            box = [(v + d) * zoom for v, d in ((x, -130), (y, -130), (x, 130), (y, 130))]
            pen.rounded_rectangle(box, radius=26 * zoom, fill="#231d1a")
        if mark == YOU:
            color = "#6b3018" if faded else "#f0621f"
            stroke((x - 75, y - 75), (x + 75, y + 75), 30, color)
            stroke((x - 75, y + 75), (x + 75, y - 75), 30, color)
        elif mark == MACHINE:
            color = "#5c5650" if faded else "#f1e9df"
            box = [(v + d) * zoom for v, d in ((x, -92), (y, -92), (x, 92), (y, 92))]
            pen.ellipse(box, outline=color, width=30 * zoom)
        elif line is None:
            pen.text((x * zoom, y * zoom), str(i + 1), font=font, fill="#5f554e", anchor="mm")
    image.resize((size, size + strip), Image.LANCZOS).save(path)


# --- Proyector -------------------------------------------------------------

def run(*args):
    return subprocess.run([EXE, *args], capture_output=True, text=True, encoding="utf-8")


def publish(picture, title, description, actions, show=False):
    args = ["publish", "image", str(picture), "--id", ID, "--title", title,
            "--description", description, "--agent", "claude"]
    for action in actions:
        args += ["--action", action]
    result = run(*args, *(["--show"] if show else []))
    if result.returncode:
        sys.exit(f"no se pudo publicar el tablero: {result.stderr.strip()}")


def remove_old_games():
    """Earlier boards of this script; one still being played ends by itself."""
    for item in json.loads(run("list", "--json").stdout or "[]"):
        if item["id"].startswith(PREFIX) and item["id"][len(PREFIX):].isdigit():
            run("remove", item["id"])


def answer():
    """The id of the action the user chose for the board on screen."""
    started = time.monotonic()
    while time.monotonic() - started < IDLE_LIMIT:
        result = run("wait", ID, "--timeout", "20")
        if result.returncode == 0:
            return json.loads(result.stdout)["action_id"]
        # 2 is "no answer yet"; anything else means the game was deleted.
        if result.returncode != 2 or run("show", ID).returncode:
            raise Gone("la proyección ya no existe")
    raise Gone("nadie jugó en 15 minutos")


class Game:
    def __init__(self, level, picture):
        self.level = level
        self.picture = picture
        self.tally = {YOU: 0, MACHINE: 0, None: 0}
        self.shown = False

    def show(self, board, title, actions, last=None):
        draw(board, self.picture, last)
        tally = f"Tú {self.tally[YOU]} · Máquina {self.tally[MACHINE]} · Empates {self.tally[None]}"
        text = f"Eres la X. Nivel {LEVEL_NAMES[self.level]}. {tally}"
        # Only the first board opens the window: later ones must not take the focus.
        publish(self.picture, title, text, actions, show=not self.shown)
        self.shown = True

    def play(self, you_start):
        """One game; returns the winner, or None for a draw."""
        board, last, notice = [" "] * 9, None, None
        turn = YOU if you_start else MACHINE
        while not winning_line(board) and free(board):
            if turn == MACHINE:
                last = machine_move(board, self.level)
                board[last] = MACHINE
                turn = YOU
                continue
            # All nine stay, so that key 5 is always square 5.
            actions = [f"c{i + 1}:{i + 1 if cell == ' ' else cell}" for i, cell in enumerate(board)]
            self.show(board, notice or "Gato: te toca", actions, last)
            choice = answer()
            square = int(choice[1:]) - 1
            if board[square] != " ":
                notice = f"La casilla {square + 1} ya está ocupada"
                continue
            board[square], notice, turn = YOU, None, MACHINE
        line = winning_line(board)
        winner = board[line[0]] if line else None
        self.tally[winner] += 1
        self.final = board
        return winner

    def loop(self):
        you_start = True
        while True:
            winner = self.play(you_start)
            title = {YOU: "¡Ganaste!", MACHINE: "Ganó la máquina", None: "Empate"}[winner]
            levels = [f"{name}:Nivel {LEVEL_NAMES[name]}" for name in LEVELS if name != self.level]
            self.show(self.final, title, ["again:Otra partida", *levels, "end:Terminar"])
            choice = answer()
            if choice == "end":
                self.show(self.final, "Gato: partida terminada", [])
                return
            if choice in LEVELS:
                self.level = choice
            you_start = not you_start


def main():
    parser = argparse.ArgumentParser(description="Juego de gato dentro de Proyector")
    parser.add_argument("--nivel", choices=LEVELS, default="normal")
    level = parser.parse_args().nivel
    remove_old_games()
    with tempfile.TemporaryDirectory() as folder:
        game = Game(level, Path(folder) / "gato.png")
        try:
            game.loop()
        except Gone as reason:
            print(f"Fin del juego: {reason}.")
            if run("show", ID).returncode == 0:
                run("update", ID, "--title", "Gato: partida terminada", "--clear-actions")
    t = game.tally
    print(f"Tú {t[YOU]} - Máquina {t[MACHINE]} - Empates {t[None]}")


if __name__ == "__main__":
    main()
