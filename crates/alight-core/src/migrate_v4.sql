-- v4: older versions marked every file 'failed' when ExifTool was missing, so those files were never
-- read once it was installed. Retry all failed reads once.
UPDATE file SET meta_status = 'pending' WHERE meta_status = 'failed';
