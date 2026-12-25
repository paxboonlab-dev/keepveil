// Suppress automatic biometric unlock right after the user locks the vault manually.
let suppressed = false;

export function suppressNextAutoBiometric(): void {
  suppressed = true;
}

export function consumeSuppressAutoBiometric(): boolean {
  const was = suppressed;
  suppressed = false;
  return was;
}
