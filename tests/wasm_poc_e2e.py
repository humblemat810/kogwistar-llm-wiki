"""
End-to-end WASM PGlite POC test using Playwright (Firefox, headless).

Verifies both:
  - Core layer: kogwistar-wasm (port 8000)
  - App layer: kogwistar-llm-wiki-wasm (port 8001)

Each page has 4 proof buttons:
  1. Load WASM
  2. Bind database
  3. Run workload
  4. Server version

All must report "pass", and the workload must return consistent == true.
"""

import asyncio
import subprocess
import sys
from pathlib import Path

from playwright.async_api import async_playwright

CORE_URL = "http://localhost:8000/browser_test.html"
APP_URL = "http://localhost:8001/browser_test.html"

CORE_TESTS_DIR = Path("kogwistar/rust/crates/kogwistar-wasm/tests")
APP_TESTS_DIR = Path("rust/crates/kogwistar-llm-wiki-wasm/tests")


async def _read_results(page) -> str:
    """Read the results div text content."""
    try:
        return await page.locator("#results").text_content(timeout=10000)
    except Exception as e:
        return f"ERROR reading results: {e}"


async def _last_result(page) -> tuple[str, str]:
    """Read the newest result entry as (text, css class).

    The proof page marks every entry with a `pass` or `fail` class. Checking
    the class is what makes the proof strict: the text of a failed step does
    not necessarily contain the word "fail", so a text-only check reports a
    green run for a broken workload.
    """
    try:
        entry = page.locator("#results > div").last
        text = await entry.text_content(timeout=10000)
        css_class = await entry.get_attribute("class")
        return (text or "", css_class or "")
    except Exception as e:
        return (f"ERROR reading results: {e}", "error")


async def _run_step(page, label: str, step: str, button_id: str, wait_ms: int) -> tuple[bool, str]:
    """Click one proof button and require that its newest result is a pass."""
    button = page.locator(f"#{button_id}")
    if await button.count() == 0:
        print(f"  [{label}] step {step} missing (button #{button_id})")
        return (False, f"missing button #{button_id}")
    await button.click()
    await page.wait_for_timeout(wait_ms)
    text, css_class = await _last_result(page)
    passed = css_class == "pass"
    print(f"  [{label}] step {step}: {'pass' if passed else 'FAIL'} ({css_class}) {text[:240]}")
    return (passed, text)


async def run_one(browser, url: str, label: str) -> dict:
    """Run the 4-button proof sequence on one page."""
    results = {"label": label, "url": url, "steps": {}, "ok": False}

    context = await browser.new_context()
    page = await context.new_page()
    page.set_default_timeout(30000)

    try:
        print(f"  [{label}] Loading {url}")
        await page.goto(url, wait_until="domcontentloaded")
        await page.wait_for_timeout(2000)

        passed, text = await _run_step(page, label, "load wasm", "loadBtn", 5000)
        results["steps"]["load_wasm"] = text
        if not passed:
            return results

        passed, text = await _run_step(page, label, "bind database", "bindBtn", 5000)
        results["steps"]["bind_database"] = text
        if not passed:
            return results

        passed, text = await _run_step(page, label, "run workload", "workloadBtn", 15000)
        results["steps"]["run_workload"] = text
        if not passed:
            return results
        if '"consistent":true' not in text.replace(" ", ""):
            print(f"  [{label}] workload did not report consistent == true")
            return results

        passed, text = await _run_step(page, label, "server version", "versionBtn", 5000)
        results["steps"]["server_version"] = text
        if not passed:
            return results

        results["ok"] = True
        print(f"  [{label}] ALL STEPS PASSED")

    except Exception as e:
        print(f"  [{label}] ERROR: {e}")
        results["steps"]["error"] = str(e)
    finally:
        await context.close()

    return results


async def main():
    # Start HTTP servers
    core_proc = subprocess.Popen(
        [sys.executable, "-m", "http.server", "8000", "--directory", str(CORE_TESTS_DIR)],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    app_proc = subprocess.Popen(
        [sys.executable, "-m", "http.server", "8001", "--directory", str(APP_TESTS_DIR)],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )

    try:
        await asyncio.sleep(3)

        async with async_playwright() as p:
            browser = await p.firefox.launch(headless=True)

            print("=" * 60)
            print("WASM PGlite POC End-to-End Test (Firefox headless)")
            print("=" * 60)

            print("\n--- Core layer: kogwistar-wasm ---")
            core_result = await run_one(browser, CORE_URL, "core")

            print("\n--- App layer: kogwistar-llm-wiki-wasm ---")
            app_result = await run_one(browser, APP_URL, "app")

            await browser.close()

    finally:
        core_proc.terminate()
        app_proc.terminate()

    all_ok = core_result["ok"] and app_result["ok"]
    print("\n" + "=" * 60)
    print(f"OVERALL: {'PASS' if all_ok else 'FAIL'}")
    print("=" * 60)

    return 0 if all_ok else 1


if __name__ == "__main__":
    sys.exit(asyncio.run(main()))
