-- Files tagged by yt-dlp carry the date as YYYYMMDD, and the whole number was
-- stored as the year, so albums read "20211209 · 2 tracks". New scans take the
-- first four digits; this corrects the rows already stored, which a scan skips
-- because their files have not changed.
UPDATE tracks SET year = year / 10000 WHERE year BETWEEN 10000101 AND 99991231;
