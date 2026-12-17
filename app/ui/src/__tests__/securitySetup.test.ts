import { describe, expect, it } from 'vitest';
import { passwordStrength } from '../SecuritySetup';

describe('passwordStrength', () => {
  it('empty password has no strength', () => {
    expect(passwordStrength('')).toEqual({ score: 0, label: '' });
  });

  it('short password stays weak', () => {
    const r = passwordStrength('abc');
    expect(r.score).toBeLessThan(2);
    expect(['Too short', 'Weak']).toContain(r.label);
  });

  it('8+ characters earn a point', () => {
    expect(passwordStrength('abcdefgh').score).toBeGreaterThanOrEqual(1);
  });

  it('length plus mixed case reaches fair', () => {
    const r = passwordStrength('Abcdefgh');
    expect(r.score).toBeGreaterThanOrEqual(2);
    expect(r.label).toBe('Fair');
  });

  it('digits and symbols push toward strong', () => {
    const r = passwordStrength('Abcdefgh1!');
    expect(r.score).toBeGreaterThanOrEqual(3);
    expect(['Good', 'Strong']).toContain(r.label);
  });

  it('long complex password is strong', () => {
    const r = passwordStrength('Abcdefghijk1!');
    expect(r.score).toBe(4);
    expect(r.label).toBe('Strong');
  });
});
