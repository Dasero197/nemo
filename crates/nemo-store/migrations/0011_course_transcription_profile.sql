-- Profil ASR propre à chaque cours. Les cours existants héritent des defaults Nemo.
ALTER TABLE courses
ADD COLUMN transcription_profile_json TEXT NOT NULL DEFAULT '{}';
