-- Synthetic Tranquility link without credentials on pyfa-schema-51.sql.
INSERT INTO characters (ID, name, defaultLevel, secStatus) VALUES (3, 'Test pilot', 0, 0.5);
INSERT INTO "ssoCharacter" (ID, client, characterID, characterName, server, refreshToken, accessToken, accessTokenExpires)
VALUES (1, lower(hex(zeroblob(32))), 123, 'Test pilot', 'Tranquility', '', '', '2000-01-01');
INSERT INTO "ssoCharacterMap" VALUES (3, 1);
