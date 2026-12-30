import { describe, expect, it } from 'vitest';
import { messages, translate, type Locale, type TranslationKey } from './i18n';

describe('i18n resources', () => {
  it('keeps the same non-empty keys in every locale', () => {
    const keys = Object.keys(messages.en) as TranslationKey[];
    const locales: Locale[] = ['en', 'ru'];

    for (const locale of locales) {
      expect(Object.keys(messages[locale]).sort()).toEqual([...keys].sort());
      for (const key of keys) {
        expect(messages[locale][key].trim().length).toBeGreaterThan(0);
      }
    }
  });

  it('uses matching interpolation placeholders across locales', () => {
    const placeholderPattern = /\{(\w+)\}/g;
    const keys = Object.keys(messages.en) as TranslationKey[];

    for (const key of keys) {
      const enPlaceholders = [...messages.en[key].matchAll(placeholderPattern)]
        .map((match) => match[1])
        .sort();
      const ruPlaceholders = [...messages.ru[key].matchAll(placeholderPattern)]
        .map((match) => match[1])
        .sort();
      expect(ruPlaceholders, `placeholders for ${key}`).toEqual(enPlaceholders);
    }
  });

  it('translates and interpolates values', () => {
    expect(translate('en', 'common.noData')).toBe('No data');
    expect(translate('ru', 'common.noData')).toBe('Нет данных');
    expect(translate('en', 'app.status.ready', { version: '0.1.0' })).toBe(
      'Backend ready · v0.1.0',
    );
  });
});
